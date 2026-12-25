//! Every layer blend mode against an independent f64 reference, through each
//! compositor path that applies a layer's blend, at every document depth and
//! in both blend spaces.
use super::*;
use layer_core::color::source::SourceImage;
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::authored::*;
use layer_core::{BlendRange, BlendSpace, Document, EffectInstance, LayerBlend, SceneView, SceneScope};

const EXTENT: [u32; 2] = [64, 32];
const DIVISOR: f64 = 1. / 16384.;
const BACKDROP: [f32; 4] = [0.25, 0.5, 0.125, 0.75];

pub(super) type Rgb = [f64; 3];
pub(super) type Rgba = [f64; 4];

fn lum(c: Rgb, w: Rgb) -> f64 {
    c[0] * w[0] + c[1] * w[1] + c[2] * w[2]
}
fn set_lum(c: Rgb, l: f64, w: Rgb, float: bool) -> Rgb {
    let shift = l - lum(c, w);
    let mut r = c.map(|v| v + shift);
    let low = r.into_iter().fold(f64::INFINITY, f64::min);
    let high = r.into_iter().fold(f64::NEG_INFINITY, f64::max);
    if low < 0. {
        r = r.map(|v| l + (v - l) * l / (l - low).max(1e-6));
    }
    if !float && high > 1. {
        r = r.map(|v| l + (v - l) * (1. - l) / (high - l).max(1e-6));
    }
    r
}
fn sat(c: Rgb) -> f64 {
    c.into_iter().fold(f64::NEG_INFINITY, f64::max) - c.into_iter().fold(f64::INFINITY, f64::min)
}
fn set_sat(c: Rgb, s: f64) -> Rgb {
    let low = c.into_iter().fold(f64::INFINITY, f64::min);
    let high = c.into_iter().fold(f64::NEG_INFINITY, f64::max);
    if high <= low { [0.; 3] } else { c.map(|v| (v - low) * s / (high - low)) }
}
fn burn(s: f64, d: f64) -> f64 {
    if d >= 1. { 1. } else if s <= 0. { 0. } else { 1. - ((1. - d) / s.max(DIVISOR)).min(1.) }
}
fn dodge(s: f64, d: f64) -> f64 {
    if d <= 0. { 0. } else if s >= 1. { 1. } else { (d / (1. - s).max(DIVISOR)).min(1.) }
}
fn hard_light(s: f64, d: f64) -> f64 {
    if s > 0.5 { 1. - 2. * (1. - s) * (1. - d) } else { 2. * s * d }
}

/// The blend of straight source `s` over straight backdrop `d`.
pub(super) fn blend(s: Rgb, d: Rgb, mode: LayerBlend, float: bool, w: Rgb, space: BlendSpace) -> Rgb {
    use LayerBlend as B;
    let unit = |c: Rgb| c.map(|v| v.clamp(0., 1.));
    let outside: Rgb = std::array::from_fn(|i| if float { d[i] - d[i].clamp(0., 1.) } else { 0. });
    let (s, d) = if mode.range() == BlendRange::Unit { (unit(s), unit(d)) } else { (s, d) };
    let each = |f: &dyn Fn(f64, f64) -> f64| -> Rgb { std::array::from_fn(|i| f(s[i], d[i])) };
    let bounded = |v: f64| if float { v } else { v.clamp(0., 1.) };
    match mode {
        B::Normal => s,
        B::Multiply => each(&|s, d| s * d),
        B::Screen => each(&|s, d| if float { s + d - s.min(1.) * d.min(1.) } else { s + d - s * d }),
        B::Add | B::AddGlow => each(&|s, d| if float { s + d } else { (s + d).min(1.) }),
        B::Overlay => each(&|s, d| hard_light(d, s)),
        B::SoftLight if space == BlendSpace::Perceptual => each(&|s, d| {
            if s > 0.5 { 2. * d * (1. - s) + d.sqrt() * (2. * s - 1.) } else { 2. * d * s + d * d * (1. - 2. * s) }
        }),
        B::SoftLight => {
            let soft = each(&|s, d| {
                let curve = if d > 0.25 { d.sqrt() } else { ((16. * d - 12.) * d + 4.) * d };
                if s > 0.5 { d + (2. * s - 1.) * (curve - d) } else { d - (1. - 2. * s) * d * (1. - d) }
            });
            std::array::from_fn(|i| soft[i] + outside[i])
        }
        B::Color => set_lum(s, lum(d, w), w, float),
        B::Darken => each(&f64::min),
        B::Lighten => each(&f64::max),
        B::ColorBurn => each(&burn),
        B::LinearBurn => each(&|s, d| (s + d - 1.).max(0.)),
        B::ColorDodge | B::GlowDodge => each(&dodge),
        B::HardLight => each(&hard_light),
        B::VividLight => each(&|s, d| if s <= 0. { 0. } else if s >= 1. { 1. } else if s < 0.5 { burn(2. * s, d) } else { dodge(2. * s - 1., d) }),
        B::LinearLight => each(&|s, d| bounded((d + 2. * s - 1.).max(0.))),
        B::PinLight => each(&|s, d| bounded(if s < 0.5 { d.min(2. * s) } else { d.max(2. * s - 1.) })),
        B::HardMix => each(&|s, d| if s + d > 1. || d >= 1. { 1. } else { 0. }),
        B::Difference => each(&|s, d| (d - s).abs()),
        B::Exclusion => each(&|s, d| s + d - 2. * s * d),
        B::Subtract => each(&|s, d| (d - s).max(0.)),
        B::Divide => each(&|s, d| {
            let divided = d / s.max(DIVISOR);
            if float { divided } else if s <= 0. { if d > 0. { 1. } else { 0. } } else { divided.min(1.) }
        }),
        B::Hue => set_lum(set_sat(s, sat(d)), lum(d, w), w, float),
        B::Saturation => set_lum(set_sat(d, sat(s)), lum(d, w), w, float),
        B::Luminosity => set_lum(d, lum(s, w), w, float),
        B::DarkerColor => if lum(s, w) < lum(d, w) { s } else { d },
        B::LighterColor => if lum(s, w) > lum(d, w) { s } else { d },
        B::PassThrough => unreachable!("only groups pass through"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Form {
    /// Source over backdrop.
    Composite,
    /// Inside the backdrop's coverage, keeping its alpha.
    Clip,
}
pub(super) fn straight(p: Rgba) -> Rgb {
    if p[3] > 0. { [p[0] / p[3], p[1] / p[3], p[2] / p[3]] } else { [0.; 3] }
}
pub(super) fn combine(form: Form, s: Rgb, sa: f64, dst: Rgba, b: Rgb) -> Rgba {
    let da = dst[3];
    match form {
        Form::Composite => {
            let rgb: Rgb = std::array::from_fn(|i| (1. - sa) * dst[i] + (1. - da) * s[i] * sa + sa * da * b[i]);
            [rgb[0], rgb[1], rgb[2], sa + da * (1. - sa)]
        }
        Form::Clip => {
            let rgb: Rgb = std::array::from_fn(|i| dst[i] + (b[i] * da - dst[i]) * sa);
            [rgb[0], rgb[1], rgb[2], da]
        }
    }
}
fn glow(form: Form, s: Rgb, sa: f64, dst: Rgba, d: Rgb, mode: LayerBlend, float: bool) -> Rgba {
    let da = dst[3];
    if mode == LayerBlend::AddGlow {
        let (a, weight) = match form {
            Form::Composite => ((sa + da).min(1.), 1.),
            Form::Clip => (da, da),
        };
        let rgb: Rgb = std::array::from_fn(|i| {
            let sum = dst[i] + s[i] * sa * weight;
            if float { sum } else { sum.min(a) }
        });
        return [rgb[0], rgb[1], rgb[2], a];
    }
    let dodged: Rgb = std::array::from_fn(|i| {
        let du = d[i].clamp(0., 1.);
        (d[i] - du + dodge((s[i] * sa).clamp(0., 1.), du)) * da
    });
    match form {
        Form::Composite => {
            let rgb: Rgb = std::array::from_fn(|i| s[i] * sa * (1. - da) + dodged[i]);
            [rgb[0], rgb[1], rgb[2], sa + da * (1. - sa)]
        }
        Form::Clip => [dodged[0], dodged[1], dodged[2], da],
    }
}
/// The reference result and its range under operand perturbations of a few
/// f32 ulps, which is where branches and divisions are ill-conditioned.
#[allow(clippy::too_many_arguments)] // The reference's operands.
fn expected(form: Form, s: Rgb, sa: f64, dst: Rgba, mode: LayerBlend, float: bool, w: Rgb, space: BlendSpace) -> [Rgba; 2] {
    let d = straight(dst);
    let nudge = |c: Rgb, k: f64| c.map(|v| v + k * (v.abs() * 2e-6 + 1e-7));
    let mut range = [[f64::INFINITY; 4], [f64::NEG_INFINITY; 4]];
    for i in [-1., 0., 1.] {
        for j in [-1., 0., 1.] {
            let result = match mode {
                LayerBlend::AddGlow | LayerBlend::GlowDodge => glow(form, nudge(s, i), sa, dst, nudge(d, j), mode, float),
                _ => combine(form, s, sa, dst, blend(nudge(s, i), nudge(d, j), mode, float, w, space)),
            };
            for c in 0..4 {
                range[0][c] = range[0][c].min(result[c]);
                range[1][c] = range[1][c].max(result[c]);
            }
        }
    }
    range
}

fn tolerance(depth: SampleDepth, value: f64) -> f64 {
    match depth {
        SampleDepth::U8 => 1. / 255.,
        SampleDepth::U16 => 1. / 65535.,
        _ => 1e-5 * value.abs().max(1.),
    }
}

fn display_tolerance(depth: SampleDepth, precision: crate::display_precision::DisplayPrecision, value: f64) -> f64 {
    let base = tolerance(depth, value);
    if precision == crate::display_precision::DisplayPrecision::Half {
        base.max(value.abs() / 2048. + 2f64.powi(-24))
    } else {
        base
    }
}

/// A layer from straight RGBA, quantized to the document's depth.
fn source(depth: SampleDepth, pixel: impl Fn(u32, u32) -> [f32; 4]) -> Arc<SourceImage> {
    crate::test_support::depth_source(EXTENT, depth, RgbSpace::Srgb, 16 * 1024 * 1024, pixel)
}

/// Straight probe colors: extended in float documents.
fn scale(depth: SampleDepth) -> f32 {
    if depth.is_float() { 3. } else { 1. }
}
fn top(depth: SampleDepth) -> Arc<SourceImage> {
    let k = scale(depth);
    source(depth, |x, y| {
        let (u, v) = (x as f32 / 63., y as f32 / 31.);
        [(1. - v) * k, ((x * 7 % 64) as f32 / 63.) * k * 0.8, (0.5 + 0.5 * (u - v)) * k, ((y as f32 - 2.) / 24.).clamp(0., 1.)]
    })
}
fn bottom(depth: SampleDepth) -> Arc<SourceImage> {
    let k = scale(depth);
    source(depth, |x, y| {
        let (u, v) = (x as f32 / 63., y as f32 / 31.);
        [u * k, ((y * 5 % 32) as f32 / 31.) * k * 0.9, (1. - 0.5 * (u + v)) * k, ((x % 32) as f32 / 20.).clamp(0., 1.)]
    })
}
/// The straight color the probe filters write at a pixel center.
fn probe(depth: SampleDepth, [x, y]: [u32; 2]) -> Rgb {
    let p = [f64::from(x) + 0.5, f64::from(y) + 0.5];
    let k = f64::from(scale(depth)) * 0.9;
    [p[0] / 64. * k, p[1] / 32. * k, (1. - (p[0] + p[1]) / 96.) * k]
}
/// Straight linear `c` as the composite of `space` holds it.
pub(super) fn held(c: Rgb, space: BlendSpace) -> Rgb {
    if space == BlendSpace::Linear { c } else { c.map(|v| RgbSpace::Srgb.encode(v)) }
}
/// A composite pixel of `space` as linear premultiplied values.
pub(super) fn linear(p: Rgba, space: BlendSpace) -> Rgba {
    if space == BlendSpace::Linear || p[3] <= 0. {
        return p;
    }
    let rgb = straight(p).map(|v| RgbSpace::Srgb.decode(v) * p[3]);
    [rgb[0], rgb[1], rgb[2], p[3]]
}
fn probe_effect(depth: SampleDepth, image: bool) -> Arc<EffectInstance> {
    let mut program = (*fixture("exposure").program()).clone();
    let k = f64::from(scale(depth)) * 0.9;
    let name = if image { "blend_probe_image" } else { "blend_probe" };
    program.id = format!("{name}_{}", depth.bytes()).into();
    program.wgsl = format!(
        "fn {name}(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{{return vec4<f32>(vec3<f32>(p.x/64.,p.y/32.,1.-(p.x+p.y)/96.)*{k:.3}*c.a,c.a);}}"
    )
    .into();
    program.entry = name.into();
    program.parameters = Arc::new([]);
    program.lookups = Arc::new([]);
    program.constraints = Arc::new([]);
    program.passes = if image {
        Arc::new([layer_core::EffectPass {
            entry: name.into(),
            sampling: layer_core::EffectSampling::Neighborhood { radius: 1 },
        }])
    } else {
        Arc::new([])
    };
    Arc::new(EffectInstance::new(Arc::new(program)))
}

#[derive(Clone, Copy, Debug)]
enum Path {
    /// A layer over the layers below it (scene op 4).
    Layer,
    /// A layer clipped to the base below it.
    Clip,
    /// An adjustment layer over the composite below it.
    Effect,
    /// A clipping stack's final composite over a constant backdrop, folded
    /// into its adjustment.
    Folded,
    /// A clipping stack ending in an image filter, composed from cached images.
    ImageComposition,
}
const OPACITY: f32 = 0.8;

struct Case {
    document: Document,
    /// The layer whose blend varies.
    blended: usize,
}
fn drawing(depth: SampleDepth, space: BlendSpace) -> Document {
    let mut document = Document::new(PortableId::random(), EXTENT[0], EXTENT[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let root = document.artwork.root;
    let composition = document.artwork.compositions.get_mut(root).unwrap();
    composition.color = DocumentColor { space: RgbSpace::Srgb, depth };
    composition.blend = space;
    document
}
fn paint(document: &mut Document, name: &str, image: Arc<SourceImage>) -> OccurrenceHandle {
    let source = document.artwork.paint.insert(PortableId::random(), PaintSource { domain: EXTENT, base: Some(layer_core::authored::PaintBase::new((image).into())), raster: Default::default(), operations: Arc::default() }).unwrap();
    document.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(source), name)).unwrap()
}
fn set_entries(document: &mut Document, entries: Vec<OccurrenceHandle>) {
    let root = document.composition().result;
    let stack = RecordChange::replace(&document.artwork.stacks, root, Some(Stack { entries })).unwrap();
    document.apply(layer_core::Edit::Stack(stack)).unwrap();
}
fn case(depth: SampleDepth, path: Path, space: BlendSpace) -> Case {
    let mut document = drawing(depth, space);
    let paper = *document.scene().order().last().unwrap();
    let effect = |document: &mut Document, image: bool| {
        let instance = Arc::unwrap_or_clone(probe_effect(depth, image));
        let size=document.composition().size;
        let application=document.artwork.effects.insert(PortableId::random(),EffectApplication::new(instance.program,instance.values,size)).unwrap();
        document.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(application), "Probe")).unwrap()
    };
    let top_layer = paint(&mut document, "Top", top(depth));
    let bottom_layer = paint(&mut document, "Bottom", bottom(depth));
    let (mut entries, background) = match path {
        Path::Layer => {
            document.artwork.occurrences.get_mut(top_layer).unwrap().opacity = OPACITY;
            (vec![top_layer, bottom_layer], [0.; 4])
        }
        Path::Clip => {
            let owner = document.artwork.occurrences.get_mut(top_layer).unwrap();
            owner.opacity = OPACITY;
            owner.attachment = layer_core::Attachment::Clip;
            (vec![top_layer, bottom_layer], [0.; 4])
        }
        Path::Effect => {
            let adjustment = effect(&mut document, false);
            document.artwork.occurrences.get_mut(adjustment).unwrap().opacity = OPACITY;
            (vec![adjustment, bottom_layer], [0.; 4])
        }
        Path::Folded => {
            let adjustment = effect(&mut document, false);
            document.artwork.occurrences.get_mut(adjustment).unwrap().attachment = layer_core::Attachment::Effect;
            document.artwork.occurrences.get_mut(bottom_layer).unwrap().opacity = OPACITY;
            (vec![adjustment, bottom_layer], BACKDROP)
        }
        Path::ImageComposition => {
            let filter = effect(&mut document, true);
            document.artwork.occurrences.get_mut(filter).unwrap().attachment = layer_core::Attachment::Effect;
            document.artwork.occurrences.get_mut(bottom_layer).unwrap().opacity = OPACITY;
            (vec![filter, bottom_layer, top_layer], [0.; 4])
        }
    };
    let blended = match path {
        Path::Layer | Path::Clip | Path::Effect => 0,
        Path::Folded | Path::ImageComposition => 1,
    };
    super::native_effects::solid_color(&mut document, paper);
    super::native_effects::set_effect(&mut document, paper, "color", layer_core::EffectValue::Color(
        layer_core::color::RgbColor::from_linear(RgbSpace::Srgb, background).unwrap()));
    document.artwork.occurrences.get_mut(paper).unwrap().visible = background[3] > 0.;
    entries.push(paper);
    set_entries(&mut document, entries);
    Case { document, blended }
}

fn live_at(r: &mut WgpuRasterizer, scene: SceneView<'_>, level: u32, blend_space: BlendSpace, moving: Option<OccurrenceHandle>) -> Vec<Rgba> {
    let scale = 1. / (1 << level) as f32;
    let view = ViewState {
        document_to_surface: [scale, 0., 0., scale, 0., 0.],
        ..crate::test_support::view(EXTENT)
    };
    let frame = FramePacket { view, reset_layers: true, blend_space, ..packet(scene, EXTENT) };
    let read = |r: &WgpuRasterizer| -> Vec<Rgba> {
        let display = r.scale_display.as_ref().unwrap();
        assert_eq!(display.plan.level, level as i32);
        crate::test_support::float_pixels(r, display.texture()).into_iter().map(|p| p.map(f64::from)).collect()
    };
    let Some(moving) = moving else {
        crate::test_support::submit_settled(r, frame);
        assert!(layer_render::CanvasRenderer::next_frame(r) != layer_render::FrameDemand::Work, "the composite settles");
        return read(r);
    };
    layer_render::CanvasRenderer::prepare_moving_layer(r, Some(moving));
    crate::test_support::submit_published(r, frame);
    assert!(r.scale_display.as_ref().unwrap().shows_current_reduced_grid(level as i32, PixelRect::full(EXTENT)), "level {level}: a live transform presents the reduced composition");
    let pixels = read(r);
    layer_render::CanvasRenderer::prepare_moving_layer(r, None);
    pixels
}

fn exported(r: &WgpuRasterizer, document: &Document) -> Vec<Rgba> {
    let mut capture = r
        .snapshot_gpu()
        .capture_scene(document.snapshot_with_context(r.evaluation_context()), SceneScope::All, Default::default())
        .unwrap();
    capture
        .read_region([0, 0, EXTENT[0], EXTENT[1]])
        .unwrap()
        .into_iter()
        .map(|p| p.map(f64::from))
        .collect()
}

#[test]
fn every_blend_mode_matches_the_reference_on_every_path_and_depth() {
    for (depth, space) in [
        (SampleDepth::U8, BlendSpace::Linear),
        (SampleDepth::U8, BlendSpace::Perceptual),
        (SampleDepth::U16, BlendSpace::Linear),
        (SampleDepth::U16, BlendSpace::Perceptual),
        (SampleDepth::F16, BlendSpace::Linear),
        (SampleDepth::F32, BlendSpace::Linear),
    ] {
        let w = if space == BlendSpace::Perceptual { [0.3, 0.59, 0.11] } else { RgbSpace::Srgb.to_xyz()[1] };
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth })
            .expect("physical GPU required");
        let float = depth.is_float();
        for path in [Path::Layer, Path::Clip, Path::Effect, Path::Folded, Path::ImageComposition] {
            let Case { mut document, blended } = case(depth, path, space);
            let layers = document.scene().order().len() - 1;
            let inputs: Vec<_> = document.scene().order()[..layers].iter().map(|owner| crate::test_support::isolated(&mut r, &document, *owner)).collect();
            let a = f64::from(BACKDROP[3]);
            let backdrop = held([BACKDROP[0], BACKDROP[1], BACKDROP[2]].map(f64::from), space);
            let backdrop = [backdrop[0] * a, backdrop[1] * a, backdrop[2] * a, a];
            let opacity = f64::from(OPACITY);
            let probe = |xy| held(probe(depth, xy), space);
            for mode in LayerBlend::ALL.into_iter().filter(|m| *m != LayerBlend::PassThrough) {
                let owner = document.scene().order()[blended];
                document.artwork.occurrences.get_mut(owner).unwrap().blend = mode;
                let precision = crate::display_precision::DisplayPrecision::for_scene(document.scene(), false);
                let composite = crate::test_support::settled_pixels(&mut r, &document);
                let export = exported(&r, &document);
                for (i, (actual, export)) in composite.iter().zip(&export).enumerate() {
                    let xy = [i as u32 % EXTENT[0], i as u32 / EXTENT[0]];
                    let [low, high] = match path {
                        Path::Layer => {
                            let t = inputs[0][i];
                            expected(Form::Composite, straight(t), t[3] * opacity, inputs[1][i], mode, float, w, space)
                        }
                        Path::Clip => {
                            let t = inputs[0][i];
                            expected(Form::Clip, straight(t), t[3] * opacity, inputs[1][i], mode, float, w, space)
                        }
                        Path::Effect => expected(Form::Clip, probe(xy), opacity, inputs[1][i], mode, float, w, space),
                        Path::Folded => {
                            let a = inputs[1][i][3];
                            expected(Form::Composite, probe(xy), a * opacity, backdrop, mode, float, w, space)
                        }
                        Path::ImageComposition => {
                            let a = inputs[1][i][3];
                            expected(Form::Composite, probe(xy), a * opacity, inputs[2][i], mode, float, w, space)
                        }
                    };
                    let linear_actual = linear(*actual, space);
                    let [linear_low, linear_high] = [linear(low, space), linear(high, space)];
                    for c in 0..4 {
                        let exp_tol = tolerance(depth, linear_high[c]);
                        let live_tol = display_tolerance(depth, precision, high[c]);
                        assert!(
                            actual[c] >= low[c] - live_tol && actual[c] <= high[c] + live_tol,
                            "{depth:?} {space:?} {path:?} {mode:?} at {xy:?} channel {c}: {} outside [{}, {}]",
                            actual[c], low[c], high[c]
                        );
                        assert!(
                            export[c] >= linear_low[c] - exp_tol && export[c] <= linear_high[c] + exp_tol,
                            "{depth:?} {space:?} {path:?} {mode:?} at {xy:?} channel {c}: export {} outside [{}, {}]",
                            export[c], linear_low[c], linear_high[c]
                        );
                        let diff_tol = if precision == crate::display_precision::DisplayPrecision::Half {
                            display_tolerance(depth, precision, actual[c].abs().max(actual[3].abs())) * 3.
                        } else {
                            exp_tol
                        };
                        assert!(
                            (export[c] - linear_actual[c]).abs() <= diff_tol,
                            "{depth:?} {space:?} {path:?} {mode:?} at {xy:?} channel {c}: export {} != live {}",
                            export[c], linear_actual[c]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_neutral_gray_of_soft_light_leaves_highlights_brighter_than_white_unchanged() {
    for depth in [SampleDepth::F16, SampleDepth::F32] {
        let mut document = drawing(depth, BlendSpace::Linear);
        let gray = document.soft_light_neutral();
        let neutral = paint(&mut document, "Dodge & Burn", source(depth, |_, _| [gray, gray, gray, 1.]));
        let photo = paint(&mut document, "Photo", source(depth, |x, y| [x as f32 / 16., y as f32 / 8., (x + y) as f32 / 12., 1.]));
        let paper = *document.scene().order().last().unwrap();
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).expect("physical GPU required");
        set_entries(&mut document, vec![photo, paper]);
        let before = exported(&r, &document);
        set_entries(&mut document, vec![neutral, photo, paper]);
        document.artwork.occurrences.get_mut(neutral).unwrap().blend = LayerBlend::SoftLight;
        crate::test_support::settled_pixels(&mut r, &document);
        let after = exported(&r, &document);
        assert!(before.iter().any(|p| p[0] > 3.));
        for (i, (before, after)) in before.iter().zip(&after).enumerate() {
            for c in 0..4 {
                assert!((before[c] - after[c]).abs() <= tolerance(depth, before[c]), "{depth:?} pixel {i} channel {c}: {} became {}", before[c], after[c]);
            }
        }
    }
}

#[test]
fn reduced_blend_modes_match_the_reference_at_every_depth() {
    for (depth, space) in [
        (SampleDepth::U8, BlendSpace::Linear), (SampleDepth::U8, BlendSpace::Perceptual),
        (SampleDepth::U16, BlendSpace::Linear), (SampleDepth::U16, BlendSpace::Perceptual),
        (SampleDepth::F16, BlendSpace::Linear), (SampleDepth::F32, BlendSpace::Linear),
    ] {
        let weights = if space == BlendSpace::Perceptual { [0.3, 0.59, 0.11] } else { RgbSpace::Srgb.to_xyz()[1] };
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth }).unwrap();
        for path in [Path::Layer, Path::Clip] {
            let Case { mut document, blended } = case(depth, path, space);
            let inputs = [0, 1].map(|i| crate::test_support::isolated(&mut r, &document, document.scene().order()[i]));
            for level in [1, 3] {
                let extent = EXTENT.map(|size| size >> level);
                let reduced = |input: &[Rgba]| crate::test_support::reduced(input, EXTENT, level);
                let [top, bottom] = inputs.each_ref().map(|input| reduced(input));
                for mode in LayerBlend::ALL.into_iter().filter(|m| *m != LayerBlend::PassThrough) {
                    let owner = document.scene().order()[blended];
                    document.artwork.occurrences.get_mut(owner).unwrap().blend = mode;
                    let precision = crate::display_precision::DisplayPrecision::for_scene(document.scene(), false);
                    let form = if matches!(path, Path::Clip) { Form::Clip } else { Form::Composite };
                    for settled in [false, true] {
                        let actual = live_at(&mut r, document.scene(), level, document.composition().blend, (!settled).then(|| *document.scene().order().last().unwrap()));
                        assert_eq!(actual.len(), (extent[0] * extent[1]) as usize);
                        for (i, actual) in actual.iter().enumerate() {
                            let (x, y) = (i as u32 % extent[0], i as u32 / extent[0]);
                            let [low, high] = expected(form, straight(top[i]), top[i][3] * f64::from(OPACITY), bottom[i], mode, depth.is_float(), weights, space);
                            for c in 0..4 {
                                let tol = display_tolerance(depth, precision, high[c]);
                                assert!(actual[c] >= low[c] - tol && actual[c] <= high[c] + tol,
                                    "{depth:?} {space:?} {path:?} {mode:?} level={level} settled={settled} at ({x}, {y}) channel {c}: {} outside [{}, {}]",
                                    actual[c], low[c], high[c]);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn glow_modes_add_and_dodge_a_light_at_its_coverage_like_paint_tool_sai_and_clip_studio() {
    let byte = |c: [u8; 4]| c.map(|v| f32::from(v) / 255.);
    let mut document = drawing(SampleDepth::U8, BlendSpace::Perceptual);
    let light = paint(&mut document, "Light", source(SampleDepth::U8, |_, _| byte([255, 219, 93, 131])));
    let panel = paint(&mut document, "Panel", source(SampleDepth::U8, |x, _| byte([124, 24, 59, if x < 32 { 255 } else { 128 }])));
    let paper = *document.scene().order().last().unwrap();
    document.artwork.occurrences.get_mut(paper).unwrap().visible = false;
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut check = |blend, attachment, expected: [[f64; 4]; 2]| {
        let occurrence = document.artwork.occurrences.get_mut(light).unwrap();
        (occurrence.blend, occurrence.attachment) = (blend, attachment);
        set_entries(&mut document, vec![light, panel, paper]);
        let pixels = crate::test_support::settled_pixels(&mut r, &document);
        for (x, expected) in [8, 40].into_iter().zip(expected) {
            let actual = pixels[8 * EXTENT[0] as usize + x].map(|v| v * 255.);
            assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() <= 1.), "{blend:?} {attachment:?} at x={x}: {actual:?} is not {expected:?}");
        }
    };
    check(LayerBlend::Add, layer_core::Attachment::None, [[191.3, 136.51, 106.78, 255.], [161.27, 124.55, 77.39, 193.24]]);
    check(LayerBlend::AddGlow, layer_core::Attachment::None, [[255., 136.51, 106.78, 255.], [193.24, 124.55, 77.39, 255.]]);
    check(LayerBlend::AddGlow, layer_core::Attachment::Clip, [[255., 136.51, 106.78, 255.], [128., 68.52, 53.6, 128.]]);
    check(LayerBlend::GlowDodge, layer_core::Attachment::None, [[255., 42.95, 72.6, 255.], [193.24, 77.59, 60.24, 193.24]]);
    check(LayerBlend::GlowDodge, layer_core::Attachment::Clip, [[255., 42.95, 72.6, 255.], [128., 21.56, 36.44, 128.]]);
}

#[test]
fn hard_mix_and_vivid_light_endpoints_match_photoshop_and_clip_studio() {
    let mut document = drawing(SampleDepth::U8, BlendSpace::Perceptual);
    let top = paint(&mut document, "Top", source(SampleDepth::U8, |_, _| [1., 0., 0.4, 1.]));
    let base = paint(&mut document, "Base", source(SampleDepth::U8, |_, _| [0., 1., 0.6, 1.]));
    let paper = *document.scene().order().last().unwrap();
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    for (blend, expected) in [(LayerBlend::HardMix, [0., 1., 0., 1.]), (LayerBlend::VividLight, [1., 0., 0.5, 1.])] {
        document.artwork.occurrences.get_mut(top).unwrap().blend = blend;
        set_entries(&mut document, vec![top, base, paper]);
        let actual = crate::test_support::settled_pixels(&mut r, &document)[0];
        assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() <= 1. / 255.), "{blend:?}: {actual:?} is not {expected:?}");
    }
}

#[test]
fn darker_and_lighter_color_keep_the_whole_color_with_the_lower_or_higher_luminosity() {
    let byte = |c: [u8; 3]| [f32::from(c[0]) / 255., f32::from(c[1]) / 255., f32::from(c[2]) / 255., 1.];
    let mut document = drawing(SampleDepth::U8, BlendSpace::Perceptual);
    let top = paint(&mut document, "Top", source(SampleDepth::U8, move |_, _| byte([230, 26, 26])));
    let base = paint(&mut document, "Base", source(SampleDepth::U8, move |_, _| byte([51, 128, 51])));
    let paper = *document.scene().order().last().unwrap();
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    for (blend, expected) in [(LayerBlend::DarkerColor, [230., 26., 26., 255.]), (LayerBlend::LighterColor, [51., 128., 51., 255.])] {
        document.artwork.occurrences.get_mut(top).unwrap().blend = blend;
        set_entries(&mut document, vec![top, base, paper]);
        let actual = crate::test_support::settled_pixels(&mut r, &document)[0].map(|v| v * 255.);
        assert!(actual.iter().zip(expected).all(|(a, e)| (a - e).abs() <= 1.), "{blend:?}: {actual:?} is not {expected:?}");
    }
}

#[test]
fn the_reduced_twin_of_two_coincident_half_covered_layers_is_their_moving_composition_not_their_averaged_composite() {
    for space in BlendSpace::ALL {
        let mut document = drawing(SampleDepth::U8, space);
        let half = source(SampleDepth::U8, |x, _| if x % 2 == 0 { [0.8, 0.4, 0.2, 1.] } else { [0.; 4] });
        let layers = ["Top", "Bottom"].map(|name| paint(&mut document, name, half.clone()));
        let paper = *document.scene().order().last().unwrap();
        document.artwork.occurrences.get_mut(paper).unwrap().visible = false;
        set_entries(&mut document, vec![layers[0], layers[1], paper]);
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let moving = live_at(&mut r, document.scene(), 1, space, Some(layers[0]));
        let averaged = crate::test_support::reduced(&crate::test_support::settled_pixels(&mut r, &document), EXTENT, 1);
        let twin = crate::test_support::reduced_twin(&document, 1);
        assert_eq!([twin.len(), averaged.len()], [moving.len(); 2]);
        for (i, ((twin, moving), averaged)) in twin.iter().zip(&moving).zip(&averaged).enumerate() {
            assert!((twin[3] - 0.75).abs() < 1e-6 && (averaged[3] - 0.5).abs() < 1e-6,
                "{space:?} texel {i}: per-layer averages compose to alpha 3/4, not {}, and the averaged native composite has 1/2, not {}", twin[3], averaged[3]);
            assert!(twin.iter().zip(moving).all(|(twin, moving)| (twin - moving).abs() < 1e-3),
                "{space:?} texel {i}: the twin {twin:?} is the moving layer's composition {moving:?}");
        }
    }
}

#[test]
fn a_settled_reduced_view_of_two_coincident_half_covered_layers_is_their_twin_not_their_averaged_composite() {
    for space in BlendSpace::ALL {
        let mut document = drawing(SampleDepth::U8, space);
        let half = source(SampleDepth::U8, |x, _| if x % 2 == 0 { [0.8, 0.4, 0.2, 1.] } else { [0.; 4] });
        let layers = ["Top", "Bottom"].map(|name| paint(&mut document, name, half.clone()));
        let paper = *document.scene().order().last().unwrap();
        document.artwork.occurrences.get_mut(paper).unwrap().visible = false;
        set_entries(&mut document, vec![layers[0], layers[1], paper]);
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let settled = live_at(&mut r, document.scene(), 1, space, None);
        let twin = crate::test_support::reduced_twin(&document, 1);
        assert_eq!(settled.len(), twin.len());
        for (i, (settled, twin)) in settled.iter().zip(&twin).enumerate() {
            assert!(settled.iter().zip(twin).all(|(settled, twin)| (settled - twin).abs() < 1e-3),
                "{space:?} texel {i}: the settled view {settled:?} composes the per-layer reductions {twin:?}, alpha 3/4, not the averaged native composite, alpha 1/2");
        }
    }
}

#[test]
fn brush_blend_modes_use_the_layer_formulas() {
    let w = RgbSpace::Srgb.to_xyz()[1];
    for (depth, tolerance, source, backdrop) in [
        (SampleDepth::U16, 3. / 65535., [0.7, 0.3, 0.6, 1.], [0.4, 0.2, 0.8, 1.]),
        (SampleDepth::F32, 1e-5, [2.5, 0.3, 0.6, 1.], [1.5, 0.2, 0.8, 1.]),
    ] {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth })
            .expect("physical GPU required");
        let extent = [128, 128];
        let mut artwork = Artwork::new(extent).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().color = DocumentColor { space: RgbSpace::Srgb, depth };
        let (_, target) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
        let document = Document::from_artwork(artwork).unwrap();
        let read = |r: &mut WgpuRasterizer| -> Rgba {
            crate::test_support::color_sample(r, layer_render::ColorSampleRequest {request_id:1,
                source:layer_render::ColorSampleSource::Composite,position:[64,64],
                area:layer_render::ColorSampleArea::Point}).rgba.map(f64::from)
        };
        for mode in [
            layer_core::BrushBlendMode::Normal,
            layer_core::BrushBlendMode::Multiply,
            layer_core::BrushBlendMode::Screen,
            layer_core::BrushBlendMode::Add,
            layer_core::BrushBlendMode::Subtract,
            layer_core::BrushBlendMode::Darken,
            layer_core::BrushBlendMode::Lighten,
            layer_core::BrushBlendMode::Overlay,
        ] {
            let frame = |r: &mut WgpuRasterizer, color: [f32; 4], blend, reset| {
                let mut batch = crate::layer_tests::batch(target);
                batch.style.rendering.blend_mode = blend;
                let dabs = [crate::layer_tests::dab(color)];
                crate::test_support::submit_ready(r, FramePacket { dabs: &dabs, dab_batches: &[batch], reset_layers: reset, ..packet(document.scene(), extent) })
                    .unwrap();
            };
            frame(&mut r, backdrop, layer_core::BrushBlendMode::Normal, true);
            let d = read(&mut r);
            frame(&mut r, source, mode, false);
            let actual = read(&mut r);
            let s = source.map(f64::from);
            let expected = blend([s[0], s[1], s[2]], straight(d), mode.into(), depth.is_float(), w, BlendSpace::Linear);
            let mode_tolerance = if depth.is_float() && mode != layer_core::BrushBlendMode::Normal {
                f64::max(tolerance, 1. / 2048.)
            } else {
                tolerance
            };
            for c in 0..3 {
                assert!(
                    (actual[c] - expected[c]).abs() <= mode_tolerance * expected[c].abs().max(1.),
                    "{depth:?} {mode:?} channel {c}: {} != {}",
                    actual[c],
                    expected[c]
                );
            }
        }
    }
}

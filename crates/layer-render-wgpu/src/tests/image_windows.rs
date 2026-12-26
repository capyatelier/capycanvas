//! Cropped captures must be the same document, including halos and clipping.
use super::*;
use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};
use layer_core::authored::*;
use layer_core::{EffectInstance, EffectKind, EffectPass, EffectSampling, Document, CoverageSnapshot, Selection};

pub(crate) fn document(extent: [u32; 2], color: DocumentColor) -> Document {
    let mut artwork = Artwork::new(extent).unwrap();
    artwork.compositions.get_mut(artwork.root).unwrap().color = color;
    Document::from_artwork(artwork).unwrap()
}
pub(crate) fn effect(doc: &mut Document, generator: bool, global: bool) -> OccurrenceHandle {
    let handle = add_effect(doc, program(generator, global));
    if !generator { return handle; }
    let stack = doc.artwork.stacks.insert(PortableId::random(),Stack { entries:vec![handle] }).unwrap();
    doc.artwork.occurrences.insert(PortableId::random(),Occurrence::new(OccurrenceContent::Stack(stack),"generated content")).unwrap()
}
pub(crate) fn add_effect(doc: &mut Document, instance: EffectInstance) -> OccurrenceHandle {
    let size=doc.composition().size;
    let application=doc.artwork.effects.insert(PortableId::random(),EffectApplication::new(instance.program,instance.values,size)).unwrap();
    doc.artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Effect(application), "window fixture")).unwrap()
}
pub(crate) fn set_entries(doc: &mut Document, entries: Vec<OccurrenceHandle>) {
    let root = doc.composition().result;
    let edit = RecordChange::replace(&doc.artwork.stacks, root, Some(Stack { entries })).unwrap();
    doc.apply(layer_core::Edit::Stack(edit)).unwrap();
}
pub(crate) fn set_mask(doc: &mut Document, owner: OccurrenceHandle, mask: CoverageSnapshot) {
    doc.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
    doc.artwork.occurrences.get_mut(owner).unwrap().mask = Some(mask.use_);
    let entries = doc.artwork.stacks.get(doc.composition().result).unwrap().entries.clone();
    set_entries(doc, entries);
}

pub(crate) fn insert_effect(doc: &mut Document, instance: EffectInstance) -> OccurrenceHandle {
    let owner = add_effect(doc, instance);
    let mut entries = doc.artwork.stacks.get(doc.composition().result).unwrap().entries.clone();
    entries.insert(0, owner);
    set_entries(doc, entries);
    owner
}

pub(crate) fn blurred_photo(extent: [u32; 2], color: DocumentColor, blend: layer_core::BlendSpace) -> (Document, OccurrenceHandle) {
    let mut doc = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    let root = doc.artwork.root;
    let composition = doc.artwork.compositions.get_mut(root).unwrap();
    composition.color = color;
    composition.blend = blend;
    let photo = doc.scene().order()[0];
    let SourceTarget::Paint(paint) = doc.scene().source_target(photo).unwrap() else { unreachable!() };
    doc.artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new((layer_core::color::source::rgba8_source(extent, |x, y| {
        [(x * 7 % 256) as u8, (y * 5 % 256) as u8, ((x ^ y) % 256) as u8, if (x / 97 + y / 61) % 3 == 0 { 140 } else { 255 }]
    })).into()));
    let mut effect = EffectInstance::new(fixture("gaussian_blur").program());
    effect.set("sigma", layer_core::EffectValue::Number(9.)).unwrap();
    let blur = insert_effect(&mut doc, effect);
    doc.working.occurrence = Some(blur);
    doc.working.target = None;
    (doc, photo)
}

pub(crate) fn program(generator: bool, global: bool) -> EffectInstance {
    let mut p = (*fixture("exposure").program()).clone();
    p.kind = if generator {
        EffectKind::Generator
    } else {
        EffectKind::Adjustment
    };
    if generator {
        p.entry = "pattern".into();
        p.wgsl = "fn pattern(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{let a=select(.31,.73,(u32(p.x)/13u+u32(p.y)/11u)%2u==0u);return vec4<f32>(vec3<f32>(fract(p.x/37.),fract(p.y/29.),.27)*a,a);}".into();
        p.passes = Arc::from([]);
    } else {
        p.entry = "horizontal".into();
        p.wgsl = if global {
            "fn horizontal(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return fx_sample(fx_extent()-p);}".into()
        } else {
            "fn horizontal(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return (fx_sample(p-vec2<f32>(3.,0.))+c+fx_sample(p+vec2<f32>(3.,0.)))/3.;} fn vertical(c:vec4<f32>,p:vec2<f32>,b:u32)->vec4<f32>{return (fx_sample(p-vec2<f32>(0.,2.))+c+fx_sample(p+vec2<f32>(0.,2.)))/3.;}".into()
        };
        p.passes = if global {
            vec![EffectPass {
                entry: "horizontal".into(),
                sampling: EffectSampling::Document,
            }]
        } else {
            vec![
                EffectPass {
                    entry: "horizontal".into(),
                    sampling: EffectSampling::Neighborhood { radius: 3 },
                },
                EffectPass {
                    entry: "vertical".into(),
                    sampling: EffectSampling::Neighborhood { radius: 2 },
                },
            ]
        }
        .into();
    }
    EffectInstance::new(Arc::new(p))
}

fn capture(
    r: &mut WgpuRasterizer,
    scene: &mut scene::Scene,
    packet: FramePacket<'_>,
    crop: PixelRect,
) -> Vec<u8> {
    let (target, _) =
        create_color_target(&r.device, [crop.width(), crop.height()], "window oracle");
    crate::test_support::submit_encoded(r, |r, encoder| {
        crate::test_support::query_ready(r, encoder, |r, encoder| {
            scene.capture_region(r, packet, &target, crop, scene::Output::Artwork(None), encoder)
        });
        let planned=scene::Scene::capture_image_bound(packet.scene,crop);
        assert!(scene.image_cache_bytes()<=planned,"crop={crop:?} actual={} planned={planned}",scene.image_cache_bytes());
    });
    crate::layer_tests::page_bytes(r, &target)
}

#[test]
fn image_windows_match_full_composition_with_halos_masks_and_clipping() {
    let extent = [777, 533];
    for space in RgbSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::U16,
        })
        .unwrap();
        for clipped in [false, true] {
            let mut document = document(extent, DocumentColor { space, depth: SampleDepth::U16 });
            let first = effect(&mut document, false, false);
            let second = effect(&mut document, false, false);
            for owner in [first, second] {
                let occurrence = document.artwork.occurrences.get_mut(owner).unwrap();
                occurrence.opacity = 0.63;
                occurrence.attachment = if clipped { layer_core::Attachment::Effect } else { layer_core::Attachment::None };
            }
            let mut mask = CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(), extent, [7, -9]);
            mask.source.default_coverage = 0.;
            crate::test_support::materialize_mask(&mut mask.source, Selection::polygon(vec![Point { x: 0., y: 0. }, Point { x: 760., y: 99. }, Point { x: 440., y: 533. }]).unwrap(), document.composition().color);
            document.artwork.coverage.insert(PortableId::random(), mask.source).unwrap();
            document.artwork.occurrences.get_mut(first).unwrap().mask = Some(mask.use_);
            let inside = effect(&mut document, true, false);
            let outside = effect(&mut document, true, false);
            let stack = document.artwork.stacks.insert(PortableId::random(), Stack { entries: vec![first, second, inside] }).unwrap();
            let mut group = Occurrence::new(OccurrenceContent::Stack(stack), "isolated");
            group.opacity = 0.79;
            let group = document.artwork.occurrences.insert(PortableId::random(), group).unwrap();
            set_entries(&mut document, vec![group, outside]);
            let packet = crate::test_support::packet(document.scene(), extent);
            crate::test_support::submit_ready(&mut r, packet).unwrap(); // Initializes real mask pages and renderer metadata.
            let mut scene = scene::Scene::new(&r).unwrap();
            let full = capture(&mut r, &mut scene, packet, PixelRect::full(extent));
            let full_cache = scene.image_cache_bytes();
            for crop in [
                PixelRect::new(249, 251, 279, 281),
                PixelRect::new(17, 33, 49, 89),
                PixelRect::new(752, 511, 777, 533),
                PixelRect::new(0, 0, 23, 27),
            ] {
                let pixels = capture(&mut r, &mut scene, packet, crop);
                for y in 0..crop.height() as usize {
                    for x in 0..crop.width() as usize {
                        let src = ((y + crop.min_y() as usize) * extent[0] as usize
                            + x
                            + crop.min_x() as usize)
                            * 16;
                        let dst = (y * crop.width() as usize + x) * 16;
                        for c in 0..4 {
                            let a = f32::from_le_bytes(pixels[dst + c * 4..dst + c * 4 + 4].try_into().unwrap());
                            let b = f32::from_le_bytes(full[src + c * 4..src + c * 4 + 4].try_into().unwrap());
                            assert!(
                                (a - b).abs() <= 2e-6,
                                "{space:?} clipped={clipped} crop={crop:?} ({x},{y}) c={c}: {a} != {b}"
                            );
                        }
                    }
                }
                assert!(
                    scene.image_cache_bytes() < full_cache / 20,
                    "cropped boundaries must allocate only their window"
                );
            }
            // Reusing the same Scene must restore full bounds, without stale pixels.
            assert_eq!(
                capture(&mut r, &mut scene, packet, PixelRect::full(extent)),
                full
            );
        }
    }
}

#[test]
fn image_windows_keep_document_sampler_dependencies_complete() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    })
    .unwrap();
    let extent = [333, 291];
    let mut document = document(extent, DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 });
    let entries = vec![effect(&mut document, false, true), effect(&mut document, false, false), effect(&mut document, true, false)];
    set_entries(&mut document, entries);
    let packet = FramePacket { view: test_view(), ..crate::test_support::packet(document.scene(), extent) };
    crate::test_support::submit_ready(&mut r, packet).unwrap();
    let mut scene = scene::Scene::new(&r).unwrap();
    let full = capture(&mut r, &mut scene, packet, PixelRect::full(extent));
    let cache = scene.image_cache_bytes();
    let crop = PixelRect::new(271, 3, 295, 19);
    let pixels = capture(&mut r, &mut scene, packet, crop);
    let full_window=scene::Scene::capture_window(packet.scene,PixelRect::full(extent),extent);
    let crop_window=scene::Scene::capture_window(packet.scene,crop,extent);
    assert_eq!(crop_window,full_window,"global remapping must retain the declared full input");
    assert_eq!(crop_window.in_frame(extent),PixelRect::full(extent));
    assert!(scene.image_cache_bytes()<cache,"global input must not force a full output allocation");
    for y in 0..crop.height() as usize {
        let a = y * crop.width() as usize * 16;
        let b = ((y + crop.min_y() as usize) * extent[0] as usize + crop.min_x() as usize) * 16;
        assert_eq!(
            &pixels[a..a + crop.width() as usize * 16],
            &full[b..b + crop.width() as usize * 16]
        );
    }
}

#[test]
fn retained_off_frame_source_blurs_into_frame_and_matches_larger_reference() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let source = crate::test_support::depth_source([64, 32], SampleDepth::F32, color.space, 1 << 20,
        |x, y| if (20..32).contains(&x) && (7..25).contains(&y) { [0.7, 0.2, 0.1, 1.] } else { [0.; 4] });
    let make = |extent, offset| {
        let mut doc = crate::tests::native_effects::empty_document(extent, color);
        let mut blur = EffectInstance::new(layer_core::bundled_effect_catalog().get("gaussian_blur").unwrap().program());
        blur.set("sigma", layer_core::EffectValue::Number(4.)).unwrap();
        crate::tests::native_effects::insert_effect(&mut doc, blur);
        let paint = crate::tests::native_effects::insert_source(&mut doc, "retained source", source.clone());
        doc.artwork.occurrences.get_mut(paint).unwrap().offset = offset;
        crate::tests::native_effects::refresh(&mut doc);
        doc
    };
    let document = make([32, 32], [-32, 0]);
    let reference = make([96, 64], [0, 16]);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut scene = scene::Scene::new(&r).unwrap();
    let actual = capture(&mut r, &mut scene, crate::test_support::packet(document.scene(), [32, 32]), PixelRect::full([32, 32]));
    assert!(scene::Scene::capture_window(document.scene(), PixelRect::full([32, 32]), [32, 32]).min[0] < 0);
    let expected = capture(&mut r, &mut scene, crate::test_support::packet(reference.scene(), [96, 64]), PixelRect::new(32, 16, 64, 48));
    let actual = crate::test_support::floats(&actual);
    let expected = crate::test_support::floats(&expected);
    assert!(actual.iter().any(|pixel| pixel[3] > 0.01), "retained marks outside the frame must contribute inside it");
    assert!(crate::test_support::max_error(&actual, &expected) < 3e-5);
}

#[test]
fn filters_end_a_small_layer_like_the_same_pixels_on_a_full_layer() {
    let extent = [256u32, 192];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let gpu = r.snapshot_gpu();
    let texel = |x: u32, y: u32| [(x * 3 % 256) as u8, (y * 5 % 256) as u8, 90, 255];
    let layer = |size: [u32; 2], origin: [i64; 2], instance: EffectInstance| {
        let mut doc = super::native_effects::empty_document(extent, color);
        let full = size == extent;
        let [x0, y0] = origin.map(|v| v as u32);
        let source = layer_core::color::source::rgba8_source(size, |x, y| if !full { texel(x, y) }
            else if (x0..x0 + 64).contains(&x) && (y0..y0 + 48).contains(&y) { texel(x - x0, y - y0) } else { [0; 4] });
        let paint = super::native_effects::insert_source(&mut doc, "Picture", source);
        if !full {
            let edit = doc.move_layers_edit(&[(paint, origin)]).unwrap();
            doc.apply(edit).unwrap();
        }
        let effect = add_effect(&mut doc, instance);
        doc.artwork.occurrences.get_mut(effect).unwrap().attachment = Attachment::Effect;
        set_entries(&mut doc, vec![effect, paint]);
        doc
    };
    let filters: Vec<_> = layer_core::bundled_effect_catalog().filters().iter().map(|filter| filter.program())
        .filter(|program| program.alpha == layer_core::EffectAlpha::Filter && !program.passes.is_empty()).collect();
    assert!(filters.iter().any(|program| program.id.as_ref() == "gaussian_blur") && filters.len() > 10);
    for program in filters {
        for origin in [[0, 0], [70, 50]] {
            let [small, full] = [[64, 48], extent].map(|size| layer(size, origin, EffectInstance::new(program.clone())));
            let captured = [&small, &full].map(|doc| gpu.capture_scene(doc.snapshot(), layer_core::SceneScope::All, Default::default()).unwrap()
                .read_region([0, 0, extent[0], extent[1]]).unwrap());
            let shown = [1u32, 4].into_iter().filter(|_| !program.time).map(|side| (side, [&small, &full].map(|doc| {
                let mut view = crate::tests::test_view();
                (view.width_px, view.height_px) = (extent[0] / side, extent[1] / side);
                let scale = 1. / side as f32;
                view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
                let mut frame = crate::test_support::packet(doc.scene(), extent);
                frame.view = view;
                frame.composite_all = false;
                crate::test_support::submit_settled(&mut r, frame);
                crate::scene::scale::tests::display_pixels(&r)
            })));
            for (side, [small, full]) in shown.chain([(0, captured)]) {
                let worst = small.iter().flatten().zip(full.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                assert!(worst < 0.02, "{} at {origin:?}, 1:{side}: {worst}", program.id);
            }
        }
    }
}

use super::*;
use crate::test_support::{complete, view};
use layer_core::{Document, authored::{Artwork, OccurrenceHandle, PaintSource, SourceTarget}};
use layer_core::color::{ColorProfile, DocumentColor, SampleDepth, RgbSpace, rgb, source::*};
use layer_render::ThumbnailTarget;

fn source(space: RgbSpace, codes: [u16; 4]) -> Document {
    let mut builder = SourceBuilder::new(
        [256; 2],
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile: ColorProfile::Builtin(space),
            profile_assumed: false,
        },
        4 * 1024 * 1024,
    )
    .unwrap();
    let row: Vec<_> = codes
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>()
        .repeat(256);
    for _ in 0..256 {
        builder.push_row(&row).unwrap();
    }
    let mut layer = document("profiled photo");
    paint_mut(&mut layer).base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
    layer
}
fn document(name: &str) -> Document {
    let mut artwork = Artwork::new([256; 2]).unwrap();
    crate::test_support::add_paint(&mut artwork, name, [256; 2]);
    Document::from_artwork(artwork).unwrap()
}
fn owner(document: &Document) -> OccurrenceHandle { document.scene().order()[0] }
fn paint_mut(document: &mut Document) -> &mut PaintSource {
    let SourceTarget::Paint(target) = document.scene().source_target(owner(document)).unwrap() else { unreachable!() };
    document.artwork.paint.get_mut(target).unwrap()
}
fn frame(r: &mut WgpuRasterizer, layer: &mut Document) {
    let root = layer.artwork.root;
    layer.artwork.compositions.get_mut(root).unwrap().color = r.document_color;
    crate::test_support::submit_settled(r, FramePacket { reset_layers: true, ..packet(layer.scene(), [256; 2]) });
}
fn linear(space: RgbSpace, codes: [u16; 4], target: RgbSpace) -> [f64; 3] {
    rgb::apply(
        space.linear_transform(target),
        std::array::from_fn(|c| space.decode(f64::from(codes[c]) / 65535.)),
    )
}
fn bytes(rgb: [f64; 3], alpha: f64) -> [u8; 4] {
    let mut out = [0; 4];
    for c in 0..3 {
        out[c] = (RgbSpace::Srgb.encode(rgb[c]).clamp(0., 1.) * 255.).round() as u8;
    }
    out[3] = (alpha * 255.).round() as u8;
    out
}
/// Straight color transformation followed by reassociation with the original
/// coverage. Transparent pixels never show a warning. This CPU path is the
/// reference for managed UI patches and the presenter shader.
fn apply_proof(
    lut: &layer_color::ProofLut,
    rgba: [f32; 4],
    proof: bool,
    warnings: bool,
) -> [f32; 4] {
    let alpha = rgba[3];
    if alpha <= 0. || (!proof && !warnings) {
        return rgba;
    }
    let encoded: [f32; 3] =
        std::array::from_fn(|i| lut.space().encode(f64::from(rgba[i] / alpha)) as f32);
    let outside = encoded.iter().any(|v| !(0. ..=1.).contains(v));
    let Ok(sample) = lut.sample(encoded.map(|v| v.clamp(0., 1.))) else {
        return rgba;
    };
    let gamut_score = if sample[4] < 5. { sample[3] } else { sample[3] / sample[4] };
    let linear = if warnings && (outside || gamut_score > 5.) {
        [0.5; 3]
    } else if proof {
        [sample[0], sample[1], sample[2]]
    } else {
        [rgba[0] / alpha, rgba[1] / alpha, rgba[2] / alpha]
    };
    [linear[0] * alpha, linear[1] * alpha, linear[2] * alpha, alpha]
}
fn close(actual: &[u8], expected: [u8; 4], context: &str) {
    assert!(
        actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
        "{context}: {actual:?} vs {expected:?}"
    );
}
fn texture(r: &WgpuRasterizer, format: wgpu::TextureFormat) -> wgpu::Texture {
    crate::create_target(&r.device, [256, 256], format, "SDR viewing reference").0
}

#[test]
fn tool_cursor_bank_draws_distinct_dark_icons_with_light_surrounds_and_clears() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [32768, 32768, 32768, 65535]));
    let mut p = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    for scale in [1., 1.5, 2., 3.] {
        let extent = (256. * scale) as u32;
        let target = crate::create_target(r.device(), [extent; 2], wgpu::TextureFormat::Rgba8UnormSrgb, "tool cursor gallery").0;
        let view = ViewState { width_px: extent, height_px: extent,
            document_to_surface: [scale, 0., 0., scale, 0., 0.] };
        p.set_cursor(r.device(), &[], crate::OutputScale::new(scale));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &target.create_view(&Default::default()), view, [0.2, 0.2, 0.2, 1.]).unwrap();
        let before = crate::layer_tests::page_bytes(&r, &target);
        let segments: Vec<_> = layer_render::TOOL_CURSOR_ICONS.iter().enumerate().map(|(i, (name, _))| {
            let from = [8. + (i % 8) as f32 * 28., 8. + (i / 8) as f32 * 28.];
            layer_render::CursorSegment { from, to: from.map(|v| v + 20.), distance: 0.,
                marker: layer_render::tool_cursor_marker(name).unwrap(), scale: 1. }
        }).collect();
        p.set_cursor(r.device(), &segments, crate::OutputScale::new(scale));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &target.create_view(&Default::default()), view, [0.2, 0.2, 0.2, 1.]).unwrap();
        let actual = crate::layer_tests::page_bytes(&r, &target);
        if let Ok(directory) = std::env::var("LAYER_TEST_ARTIFACTS") {
            let path = std::path::Path::new(&directory).join(format!("tool-cursors-{scale}.ppm"));
            let mut bytes = format!("P6\n{extent} {extent}\n255\n").into_bytes();
            bytes.extend(actual.as_chunks::<4>().0.iter().flat_map(|pixel| pixel[..3].iter().copied()));
            std::fs::write(path, bytes).unwrap();
        }
        let mut icons = std::collections::HashSet::new();
        for ((name, _), segment) in layer_render::TOOL_CURSOR_ICONS.iter().zip(&segments) {
            let mut icon = Vec::new();
            for y in (segment.from[1] * scale) as usize..(segment.to[1] * scale) as usize {
                for x in (segment.from[0] * scale) as usize..(segment.to[0] * scale) as usize {
                    icon.push(actual[(y * extent as usize + x) * 4]);
                }
            }
            assert!(icon.iter().filter(|&&v| v < 96).count() > 3, "{name} at {scale}: dark silhouette");
            assert!(icon.iter().filter(|&&v| v > 190).count() > 3, "{name} at {scale}: light surround");
            assert!(icons.insert(icon), "{name} at {scale}: distinct tool silhouette");
        }
        p.set_cursor(r.device(), &[], crate::OutputScale::new(scale));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &target.create_view(&Default::default()), view, [0.2, 0.2, 0.2, 1.]).unwrap();
        assert_eq!(crate::layer_tests::page_bytes(&r, &target), before);
    }
}

#[test]
fn presentation_wakes_for_visible_changes_and_skips_unchanged_frames() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [17000, 45000, 5000, 33000]));
    let target = texture(&r, wgpu::TextureFormat::Rgba8UnormSrgb);
    let target = target.create_view(&Default::default());
    let mut p = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    let mut v = view([256; 2]);
    let surround = [0.04, 0.08, 0.2, 1.];
    let draw = |p: &mut ViewportPresenter, r: &WgpuRasterizer, v| {
        assert!(p.needs_present(r, v, surround));
        pollster::block_on(p.prepare(r)).unwrap();
        p.present(r, &target, v, surround).unwrap();
        assert!(!p.needs_present(r, v, surround));
    };
    draw(&mut p, &r, v);
    let mut cursor = [layer_render::CursorSegment {
        from: [20., 30.], to: [50., 60.], distance: 0., marker: 1., scale: 1.,
    }];
    p.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
    draw(&mut p, &r, v);
    let before = crate::layer_tests::page_bytes(&r, target.texture());
    p.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
    assert!(!p.needs_present(&r, v, surround));
    cursor[0].marker = 6.;
    p.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
    draw(&mut p, &r, v);
    assert_ne!(before, crate::layer_tests::page_bytes(&r, target.texture()));
    p.set_cursor(r.device(), &[], crate::OutputScale::ONE);
    draw(&mut p, &r, v);
    let mut picker = layer_render::ColorPickerOverlay {
        sample_color_only: false,
        center: [100., 100.], scale: 1., radius: 46., classic: false, sample: [120., 120.],
        layer: false, original: [0.2, 0.2, 0.2, 1.], candidate: [0.5, 0.5, 0.5, 1.],
    };
    p.set_color_picker(Some(picker));
    draw(&mut p, &r, v);
    p.set_color_picker(Some(picker));
    assert!(!p.needs_present(&r, v, surround));
    picker.candidate = [0.8, 0.8, 0.8, 1.];
    p.set_color_picker(Some(picker));
    draw(&mut p, &r, v);
    p.set_color_picker(None);
    draw(&mut p, &r, v);
    v.document_to_surface[4] += 3.;
    draw(&mut p, &r, v);
    assert!(p.needs_present(&r, v, [0.; 4]));
    p.set_surface_rotation(1);
    draw(&mut p, &r, v);
    p.set_corner_radius(12.);
    draw(&mut p, &r, v);
    p.set_target_retention(crate::TargetRetention::Discarded);
    draw(&mut p, &r, v);
    frame(&mut r, &mut source(RgbSpace::Srgb, [5000, 17000, 45000, 33000]));
    draw(&mut p, &r, v);
}

#[test]
fn the_color_glass_and_its_ring_take_the_radius_they_are_given() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [17000, 45000, 5000, 65535]));
    let target = texture(&r, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut p = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    p.set_target_retention(crate::TargetRetention::Kept);
    let mut shown = |radius: Option<f32>| {
        p.set_color_picker(radius.map(|radius| layer_render::ColorPickerOverlay {
            sample_color_only: false, center: [128.5; 2], sample: [128.5; 2], scale: 1., radius, classic: false, layer: false,
            original: [0., 0., 1., 1.], candidate: [1., 0., 0., 1.],
        }));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &target.create_view(&Default::default()), view([256; 2]), [0.2, 0.2, 0.2, 1.]).unwrap();
        crate::layer_tests::page_bytes(&r, &target)
    };
    let bare = shown(None);
    for radius in [69., 86., 34.5] {
        let glass = shown(Some(radius));
        let inner = radius * 48. / 69.;
        for y in 0..256 {
            let at = (y * 256 + 128) * 4;
            let (distance, pixel) = ((y as f32 - 128.).abs(), &glass[at..at + 4]);
            if distance > radius + 1. {
                assert_eq!(pixel, &bare[at..at + 4], "{radius}: nothing {distance} from the center");
            } else if (6. ..inner - 1.).contains(&distance) {
                close(pixel, bare[at..at + 4].try_into().unwrap(), &format!("{radius}: the artwork {distance} from the center"));
            } else if (inner + 2. ..radius - 2.).contains(&distance) {
                close(pixel, if y < 128 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }, &format!("{radius}: the ring {distance} from the center"));
            }
        }
    }
    assert_eq!(shown(None), bare, "nothing of the glass stays behind");
}

fn overview_base(layer: &mut Document, base: Option<layer_core::authored::PaintBase>) {
    let SourceTarget::Paint(target)=layer.scene().source_target(owner(layer)).unwrap() else {unreachable!()};
    let mut paint=layer.artwork.paint.get(target).unwrap().clone();
    paint.base=base;
    layer.apply(layer_core::Edit::Paint(layer_core::authored::RecordChange::replace(&layer.artwork.paint,target,Some(paint)).unwrap())).unwrap();
}

fn overview_source(space: RgbSpace, codes: [u16;4]) -> Document {
    Document::from_artwork(source(space,codes).artwork).unwrap()
}

fn overview_frame(r: &mut WgpuRasterizer, layer: &mut Document, time_seconds: f32) {
    let root=layer.artwork.root;
    if layer.composition().color!=r.document_color {
        let mut composition=layer.composition().clone();
        composition.color=r.document_color;
        layer.apply(layer_core::Edit::Composition(layer_core::authored::RecordChange::replace(&layer.artwork.compositions,root,Some(composition)).unwrap())).unwrap();
    }
    crate::test_support::submit_settled(r,FramePacket {reset_layers:true,time_seconds,..packet(layer.scene(),[256;2])});
    assert!(r.has_presentable_frame());
}

#[test]
fn navigator_shows_transparency_without_a_paper_or_fill_layer() {
    let mut layer = document("Ink on transparency");
    let mut r = WgpuRasterizer::new_native_headless(layer.composition().color).unwrap();
    let mut p = ViewportPresenter::for_overview_surface(&r, wgpu::TextureFormat::Rgba32Float,
        SdrSurfaceColor::ExtendedLinearSrgb).unwrap();
    let (texture, target) = crate::create_target(r.device(), [256; 2],
        wgpu::TextureFormat::Rgba32Float, "transparent Navigator");
    for (index,alpha) in [None, Some(0), Some(128), Some(255)].into_iter().enumerate() {
        overview_base(&mut layer,alpha.map(|alpha| layer_core::authored::PaintBase::new(rgba8_source([256; 2],
            |x, _| if x < 128 { [255, 0, 0, alpha] } else { [0; 4] }).into())));
        overview_frame(&mut r, &mut layer,index as f32*0.1);
        p.set_overviews(&r, &[crate::OverviewPlacement {
            bounds: [0., 0., 256., 256.], clip: None, work_area: [[-1000.; 2]; 4],
            outline_linear: [0.; 3], scale: 1., opacity: 1.,
        }]);
        assert!(p.needs_overview_present(&r,[256;2]));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present_overviews(&r, &target, [256; 2]).unwrap();
        assert!(!p.needs_overview_present(&r,[256;2]));
        assert!(p.needs_overview_present(&r,[257,256]));
        let actual = crate::test_support::float_pixels(&r, &texture);
        for (x, checker) in [(32, 1.), (40, 0.60382734), (160, 1.), (168, 0.60382734)] {
            let a = if x < 128 { f32::from(alpha.unwrap_or(0)) / 255. } else { 0. };
            let expected = [a + checker * (1. - a), checker * (1. - a), checker * (1. - a), 1.];
            let pixel = actual[32 * 256 + x];
            assert!(pixel.into_iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5),
                "alpha={alpha:?} x={x}: {pixel:?} != {expected:?}");
        }
    }
    p.set_target_retention(crate::TargetRetention::Discarded);
    assert!(p.needs_overview_present(&r,[256;2]));
}

#[test]
fn retained_navigator_invalidates_changed_placements_and_targets() {
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U16}).unwrap();
    let mut layer=overview_source(RgbSpace::Srgb,[60000,5000,12000,65535]);
    overview_frame(&mut r,&mut layer,0.);
    let mut p=ViewportPresenter::for_overview_surface(&r,wgpu::TextureFormat::Rgba8UnormSrgb,SdrSurfaceColor::Srgb).unwrap();
    let (texture,target)=crate::create_target(r.device(),[256;2],wgpu::TextureFormat::Rgba8UnormSrgb,"retained Navigator");
    let mut placement=crate::OverviewPlacement {bounds:[0.,0.,256.,256.],clip:None,
        work_area:[[40.,40.],[100.,40.],[100.,100.],[40.,100.]],outline_linear:[0.;3],scale:1.,opacity:1.};
    let commit=|p:&mut ViewportPresenter,r:&WgpuRasterizer| {
        assert!(p.needs_overview_present(r,[256;2]));
        pollster::block_on(p.prepare(r)).unwrap();
        p.present_overviews(r,&target,[256;2]).unwrap();
        assert!(!p.needs_overview_present(r,[256;2]));
        crate::layer_tests::page_bytes(r,&texture)
    };
    p.set_overviews(&r,&[placement]);
    let mut previous=commit(&mut p,&r);
    p.set_overviews(&r,&[placement]);
    assert!(!p.needs_overview_present(&r,[256;2]));
    for change in 0..6 {
        match change {
            0=>placement.bounds=[12.,8.,220.,232.],
            1=>placement.clip=Some([24.,16.,180.,192.]),
            2=>placement.work_area=[[60.,60.],[120.,60.],[120.,120.],[60.,120.]],
            3=>placement.outline_linear=[0.,0.,1.],
            4=>placement.opacity=0.5,
            _=>placement.scale=2.,
        }
        p.set_overviews(&r,&[placement]);
        let next=commit(&mut p,&r);
        assert!(previous!=next,"placement change {change} must reach retained pixels");
        previous=next;
        p.set_overviews(&r,&[placement]);
        assert!(!p.needs_overview_present(&r,[256;2]));
    }
    p.set_surface_rotation(2);commit(&mut p,&r);
    p.set_corner_radius(12.);commit(&mut p,&r);
    p.set_overviews(&r,&[]);
    commit(&mut p,&r);
    assert!(crate::layer_tests::page_bytes(&r,&texture).as_chunks::<4>().0.iter().all(|pixel|*pixel==[0;4]));
    p.set_overviews(&r,&[]);
    assert!(!p.needs_overview_present(&r,[256;2]));
    let (_,resized)=crate::create_target(r.device(),[128,256],wgpu::TextureFormat::Rgba8UnormSrgb,"resized Navigator");
    assert!(p.needs_overview_present(&r,[128,256]));
    pollster::block_on(p.prepare(&r)).unwrap();
    p.present_overviews(&r,&resized,[128,256]).unwrap();
    assert!(!p.needs_overview_present(&r,[128,256]));
    p.set_target_retention(crate::TargetRetention::Discarded);
    assert!(p.needs_overview_present(&r,[128,256]));
    pollster::block_on(p.prepare(&r)).unwrap();
    p.present_overviews(&r,&resized,[128,256]).unwrap();
    assert!(!p.needs_overview_present(&r,[128,256]));
}

#[test]
fn retained_navigator_invalidates_a_legally_replaced_source_image() {
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U16}).unwrap();
    let mut layer=overview_source(RgbSpace::Srgb,[60000,5000,12000,65535]);
    overview_frame(&mut r,&mut layer,0.);
    let mut p=ViewportPresenter::for_overview_surface(&r,wgpu::TextureFormat::Rgba8UnormSrgb,SdrSurfaceColor::Srgb).unwrap();
    let (texture,target)=crate::create_target(r.device(),[256;2],wgpu::TextureFormat::Rgba8UnormSrgb,"changed Navigator source");
    p.set_overviews(&r,&[crate::OverviewPlacement {bounds:[0.,0.,256.,256.],clip:None,
        work_area:[[-1000.;2];4],outline_linear:[0.;3],scale:1.,opacity:1.}]);
    pollster::block_on(p.prepare(&r)).unwrap();
    p.present_overviews(&r,&target,[256;2]).unwrap();
    assert!(!p.needs_overview_present(&r,[256;2]));
    let previous=crate::layer_tests::page_bytes(&r,&texture);
    let main_before=crate::layer_tests::page_bytes(&r,r.presentation_views().unwrap()[0].texture());
    let replacement=paint_mut(&mut overview_source(RgbSpace::Srgb,[5000,60000,12000,65535])).base.clone();
    overview_base(&mut layer,replacement);
    overview_frame(&mut r,&mut layer,1.);
    assert!(!r.navigator.pending());
    let navigator_revision=r.navigator.revision;
    crate::test_support::submit_settled(&mut r,FramePacket {time_seconds:1.1,composite_all:false,..packet(layer.scene(),[256;2])});
    assert_eq!(r.navigator.revision,navigator_revision,"settled Navigator must not redraw on idle frames");
    let main_after=crate::layer_tests::page_bytes(&r,r.presentation_views().unwrap()[0].texture());
    assert!(main_before!=main_after,"legal source edit must update the display source");
    assert!(p.needs_overview_present(&r,[256;2]));
    pollster::block_on(p.prepare(&r)).unwrap();
    p.present_overviews(&r,&target,[256;2]).unwrap();
    assert!(!p.needs_overview_present(&r,[256;2]));
    assert!(previous!=crate::layer_tests::page_bytes(&r,&texture),"new Navigator image must replace retained pixels");
}

#[test]
fn retained_navigator_invalidates_inherited_proof_buffers_and_viewing_options() {
    use layer_core::color::{ProofRecipe,hdr::SdrRendition};
    let mut r=WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::DisplayP3,depth:SampleDepth::F32}).unwrap();
    overview_frame(&mut r,&mut overview_source(RgbSpace::DisplayP3,[5000,60000,12000,65535]),0.);
    let format=wgpu::TextureFormat::Rgba32Float;
    let mut parent=ViewportPresenter::for_surface(&r,format,SdrSurfaceColor::ExtendedLinearSrgb).unwrap();
    let mut p=ViewportPresenter::for_overview_surface(&r,format,SdrSurfaceColor::ExtendedLinearSrgb).unwrap();
    let (texture,target)=crate::create_target(r.device(),[256;2],format,"proofed retained Navigator");
    p.set_overviews(&r,&[crate::OverviewPlacement {bounds:[0.,0.,256.,256.],clip:None,
        work_area:[[-1000.;2];4],outline_linear:[0.;3],scale:1.,opacity:1.}]);
    let commit=|p:&mut ViewportPresenter| {
        assert!(p.needs_overview_present(&r,[256;2]));
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present_overviews(&r,&target,[256;2]).unwrap();
        assert!(!p.needs_overview_present(&r,[256;2]));
        crate::test_support::float_pixels(&r,&texture)
    };
    let unproofed=commit(&mut p);
    let luts=[RgbSpace::Srgb,RgbSpace::DisplayP3].map(|space|Arc::new(layer_color::ProofLut::build(
        RgbSpace::DisplayP3,&ProofRecipe::new("retained proof".into(),ColorProfile::Builtin(space)),||false).unwrap()));
    assert_eq!((luts[0].edge(),luts[0].space(),luts[0].dark_grid()),(luts[1].edge(),luts[1].space(),luts[1].dark_grid()));
    parent.set_proof(&r,Some(luts[0].clone()),true,false).unwrap();
    p.inherit_proof(&r,&parent);
    let first=commit(&mut p);
    assert!(unproofed!=first,"proof must change retained Navigator pixels");
    p.inherit_proof(&r,&parent);
    assert!(!p.needs_overview_present(&r,[256;2]));
    parent.set_proof(&r,Some(luts[1].clone()),true,false).unwrap();
    p.inherit_proof(&r,&parent);
    let second=commit(&mut p);
    assert!(first!=second,"equal proof option words must not hide replacement LUT samples");
    parent.set_proof(&r,Some(luts[1].clone()),false,false).unwrap();
    p.inherit_proof(&r,&parent);commit(&mut p);
    parent.set_hdr_view(&r,Some(SdrRendition {exposure:1.,..Default::default()}),1.).unwrap();
    p.inherit_proof(&r,&parent);commit(&mut p);
    let check=crate::ScreenCheck {from_view:None,surface_clips:true,bounded:true,mark:true};
    p.set_screen_check(&r,Some(check));commit(&mut p);
    p.set_screen_check(&r,Some(check));
    assert!(!p.needs_overview_present(&r,[256;2]));
    p.set_screen_check(&r,None);commit(&mut p);
}

#[test]
fn canvas_and_navigator_checker_colors_are_exact_srgb_white_and_cccccc() {
    let mut layer = document("Transparent page");
    let mut r = WgpuRasterizer::new_native_headless(layer.composition().color).unwrap();
    frame(&mut r, &mut layer);
    let (texture, target) = crate::create_target(r.device(), [256; 2],
        wgpu::TextureFormat::Rgba8UnormSrgb, "checker color reference");
    for overview in [false, true] {
        let mut presenter = if overview { ViewportPresenter::for_overview_surface } else { ViewportPresenter::for_surface }(
            &r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
        if overview {
            presenter.set_overviews(&r, &[crate::OverviewPlacement {
                bounds: [0., 0., 256., 256.], clip: None, work_area: [[-1000.; 2]; 4],
                outline_linear: [0.; 3], scale: 1., opacity: 1.,
            }]);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present_overviews(&r, &target, [256; 2]).unwrap();
        } else { pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view([256; 2]), [0.; 4]).unwrap(); }
        let actual = crate::layer_tests::page_bytes(&r, &texture);
        for (x, gray) in [(32, 255), (if overview { 40 } else { 48 }, 204)] {
            assert_eq!(&actual[(32 * 256 + x) * 4..][..4], [gray, gray, gray, 255], "overview={overview}");
        }
    }
}

#[test]
fn upright_and_level_guides_fill_whole_pixels() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [65535; 4]));
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    for (scale, columns) in [(1., 1), (2., 2), (3., 3)] {
        let extent = (64. * scale) as u32;
        let view = ViewState { width_px: extent, height_px: extent, document_to_surface: [scale, 0., 0., scale, 0., 0.] };
        let target = crate::create_target(r.device(), [extent; 2], wgpu::TextureFormat::Rgba8UnormSrgb, "guide pixels").0;
        for at in [31., 31.25, 31.5, 31.9] {
            for (from, to) in [([at, 0.], [at, 64.]), ([0., at], [64., at])] {
                presenter.set_cursor(r.device(), &[layer_render::CursorSegment::guide(from, to, [28, 113, 216], 1., 1.)], crate::OutputScale::new(scale));
                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter.present(&r, &target.create_view(&Default::default()), view, [0.2, 0.2, 0.2, 1.]).unwrap();
                let bytes = crate::layer_tests::page_bytes(&r, &target);
                let across = |i: u32| { let [x, y] = if from[0] == to[0] { [i, extent / 4] } else { [extent / 4, i] }; ((y * extent + x) * 4) as usize };
                let reds: Vec<_> = (0..extent).map(|i| bytes[across(i)]).collect();
                let filled = reds.iter().filter(|red| *red == reds.iter().min().unwrap()).count();
                assert_eq!(filled, columns, "{scale}x {from:?}");
            }
        }
    }
}

#[test]
fn native_surface_rotation_preserves_artwork_cursor_and_clipped_overview() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb, depth: SampleDepth::U16,
    }).unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [17000, 45000, 5000, 33000]));
    let view = ViewState { width_px: 192, height_px: 128,
        document_to_surface: [0.45, 0., 0., 0.35, 19., 13.] };
    let mut presenter = ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, SdrSurfaceColor::Srgb).unwrap();
    presenter.set_cursor(r.device(), &[layer_render::CursorSegment {
        from: [13., 21.], to: [73., 52.], distance: 0., marker: 1., scale: 1.,
    }], crate::OutputScale::ONE);
    presenter.set_overviews(&r, &[crate::OverviewPlacement {
        bounds: [117., 59., 57., 43.], clip: Some([127., 62., 38., 33.]),
        work_area: [[120., 64.], [163., 67.], [161., 94.], [122., 91.]],
        outline_linear: [0.1, 0.2, 0.8], scale: 1., opacity: 1.,
    }]);
    let mut reference = Vec::new();
    for turns in 0..4 {
        let [width, height] = if turns % 2 == 0 { [192, 128] } else { [128, 192] };
        let target = crate::create_target(r.device(), [width, height], wgpu::TextureFormat::Rgba8UnormSrgb, "rotated viewport reference").0;
        presenter.set_surface_rotation(turns);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target.create_view(&Default::default()), view, [0.04, 0.08, 0.2, 1.]).unwrap();
        let actual = crate::layer_tests::page_bytes(&r, &target);
        if turns == 0 { reference = actual; continue; }
        for y in 0..128usize {
            for x in 0..192usize {
                let (rx, ry) = match turns {
                    1 => (127-y, x), 2 => (191-x, 127-y), _ => (y, 191-x),
                };
                let a = (ry * width as usize + rx) * 4;
                let b = (y * 192 + x) * 4;
                assert!(actual[a..a+4].iter().zip(&reference[b..b+4]).all(|(a,b)| a.abs_diff(*b) <= 2),
                    "rotation {turns}, logical {x},{y}: {:?} != {:?}", &actual[a..a+4], &reference[b..b+4]);
            }
        }
    }
}

// Float16 is allowed only for display. Display storage and a Float16 surface each
// round once: 0.05% relative per rounding plus 3e-6 arithmetic/conversion error.
fn float_surface_close(actual: &[u8], format: wgpu::TextureFormat, expected: [f64; 3], stored: bool) {
    let half = format == wgpu::TextureFormat::Rgba16Float;
    for c in 0..4 {
        let value = if half {
            let bits = u16::from_le_bytes(actual[c * 2..c * 2 + 2].try_into().unwrap());
            let exponent = (bits >> 10) & 31;
            assert_ne!(exponent, 31, "display value must be finite");
            let mantissa = f64::from(bits & 1023);
            let magnitude = if exponent == 0 {
                mantissa * 2f64.powi(-24)
            } else {
                (1. + mantissa / 1024.) * 2f64.powi(i32::from(exponent) - 15)
            };
            if bits & 0x8000 == 0 {
                magnitude
            } else {
                -magnitude
            }
        } else {
            f64::from(f32::from_le_bytes(
                actual[c * 4..c * 4 + 4].try_into().unwrap(),
            ))
        };
        let expected = if c == 3 { 1. } else { expected[c] };
        let tolerance = 3e-6 + 0.0005 * f64::from(u8::from(stored) + u8::from(half)) * expected.abs();
        assert!(
            (value - expected).abs() <= tolerance,
            "{format:?} channel {c}: {value} vs {expected}"
        );
    }
}

#[test]
fn native_export_thumbnails_and_raw_samples_keep_their_declared_color_coordinates() {
    use layer_render::{ColorSampleArea, ColorSampleRequest, ColorSampleSource};
    for preview_space in [RgbSpace::Srgb, RgbSpace::DisplayP3] {
        for space in RgbSpace::ALL {
            for depth in [SampleDepth::U8, SampleDepth::U16] {
                let mut r =
                    WgpuRasterizer::new_native_headless(DocumentColor { space, depth }).unwrap();
                r.configure_ui_previews(preview_space).unwrap();
                for codes in [
                    [17000, 65000, 5000, 65535],
                    [64000, 30000, 8000, 17000],
                    [45000, 32000, 28000, 1],
                ] {
                    // Retain ProPhoto numbers, including values outside the working
                    // gamut. No view path may clip in document coordinates first.
                    let mut layer = source(RgbSpace::ProPhoto, codes);
                    frame(&mut r, &mut layer);
                    let before =
                        crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
                    let expected = linear(RgbSpace::ProPhoto, codes, RgbSpace::Srgb);
                    let preview = linear(RgbSpace::ProPhoto, codes, preview_space);
                    let alpha = f64::from(codes[3]) / 65535.;
                    let export = r.readback_srgb_rgba8().unwrap();
                    close(&export[0..4], bytes(expected, alpha), "sRGB export");
                    let thumbnail = crate::test_support::thumbnail(&mut r,7,ThumbnailTarget::Occurrence(owner(&layer))).bytes;
                    let i = (16 * 32 + 16) * 4;
                    close(
                        &thumbnail[i..i + 4],
                        bytes(preview.map(|v| v * alpha + 1. * (1. - alpha)), 1.),
                        "retained photo thumbnail",
                    );
                    for area in [ColorSampleArea::Point, ColorSampleArea::Average5] {
                        assert!(
                            r.request_color_sample(ColorSampleRequest {
                                request_id: 8,
                                source: ColorSampleSource::Composite,
                                position: [16, 16],
                                area,
                            })
                            .unwrap()
                        );
                        complete(&r);
                        let sample = r.take_color_sample().unwrap().unwrap();
                        let working = linear(RgbSpace::ProPhoto, codes, space);
                        for (c,&component) in working[..3].iter().enumerate() {
                            assert!(
                                (f64::from(sample.rgba[c]) - component).abs() < 3e-6,
                                "{space:?} raw {area:?}"
                            );
                        }
                        assert!((f64::from(sample.rgba[3]) - alpha).abs() < 2e-7);
                    }
                    assert_eq!(
                        crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)),
                        before
                    );
                    assert!(
                        r.paint_layers[0].pages.is_empty(),
                        "viewing must not rasterize the source"
                    );
                }
            }
        }
    }
}

#[test]
fn explicit_sdr_surfaces_transform_artwork_and_ui_without_changing_document_pixels() {
    for space in RgbSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::U16,
        })
        .unwrap();
        let codes = [17000, 65000, 5000, 17000];
        let mut layer = source(RgbSpace::ProPhoto, codes);
        frame(&mut r, &mut layer);
        assert_eq!(crate::test_support::document_texture(&r).format(),
            if space == RgbSpace::Srgb { wgpu::TextureFormat::Rgba16Float } else { wgpu::TextureFormat::Rgba32Float });
        let before = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
        for color in [
            SdrSurfaceColor::Srgb,
            SdrSurfaceColor::DisplayP3,
            SdrSurfaceColor::ExtendedLinearSrgb,
        ] {
            for format in if color == SdrSurfaceColor::ExtendedLinearSrgb {
                vec![
                    wgpu::TextureFormat::Rgba16Float,
                    wgpu::TextureFormat::Rgba32Float,
                ]
            } else {
                vec![
                    wgpu::TextureFormat::Rgba8Unorm,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                ]
            } {
                let target = texture(&r, format);
                let target_view = target.create_view(&Default::default());
                let mut presenter = ViewportPresenter::for_surface(&r, format, color).unwrap();
                let alpha = f64::from(codes[3]) / 65535.;
                let expected = linear(RgbSpace::ProPhoto, codes, color.primaries())
                    .map(|v| v * alpha + 1. * (1. - alpha));
                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter
                    .present(&r, &target_view, view([256; 2]), [0.; 4])
                    .unwrap();
                let actual = crate::layer_tests::page_bytes(&r, &target);
                let i = (16 * 256 + 16) * format.block_copy_size(None).unwrap() as usize;
                if color == SdrSurfaceColor::ExtendedLinearSrgb {
                    float_surface_close(&actual[i..], format, expected, true);
                } else {
                    close(&actual[i..i + 4], bytes(expected, 1.), "managed surface");
                }
                // Colored application surround stays sRGB-defined even on P3.
                let surround = [0.15, 0.45, 0.07, 1.];
                let expected = rgb::apply(
                    RgbSpace::Srgb.linear_transform(color.primaries()),
                    [0.15, 0.45, 0.07],
                );
                let mut outside = view([256; 2]);
                outside.document_to_surface[4] = 256.;
                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter
                    .present(&r, &target_view, outside, surround)
                    .unwrap();
                let actual = crate::layer_tests::page_bytes(&r, &target);
                if color == SdrSurfaceColor::ExtendedLinearSrgb {
                    float_surface_close(&actual, format, expected, false);
                } else {
                    close(&actual[..4], bytes(expected, 1.), "UI surround");
                }
            }
        }
        assert!(
            ViewportPresenter::for_surface(
                &r,
                wgpu::TextureFormat::Rgba8Unorm,
                SdrSurfaceColor::ExtendedLinearSrgb
            )
            .is_err()
        );
        assert_eq!(
            crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)),
            before
        );
    }
}

#[test]
fn screen_check_counts_and_marks_only_colors_the_screen_cannot_show() {
    use layer_color::screen::Chromaticities;
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 }).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = texture(&r, format);
    let target_view = target.create_view(&Default::default());
    let srgb_screen = Chromaticities::of(RgbSpace::Srgb).from_space(RgbSpace::DisplayP3);
    let check = crate::ScreenCheck { from_view: Some(srgb_screen), surface_clips: true, bounded: true, mark: false };
    let mark = bytes(rgb::apply(RgbSpace::Srgb.linear_transform(RgbSpace::DisplayP3), [0., 0.17, 1.]), 1.);
    for (codes, outside) in [([0, 65535, 0, 65535], true), ([30000, 30000, 30000, 65535], false)] {
        frame(&mut r, &mut source(RgbSpace::DisplayP3, codes));
        let mut presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::DisplayP3).unwrap();
        assert!(!presenter.check_screen(&r), "nothing to count before a check is configured");
        presenter.set_screen_check(&r, Some(check));
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target_view, view([256; 2]), [0.; 4]).unwrap();
        let plain = crate::layer_tests::page_bytes(&r, &target);
        crate::test_support::wait_until("screen count was not admitted", || presenter.check_screen(&r).then_some(()).ok_or(()));
        assert!(!presenter.check_screen(&r), "one count per unchanged view");
        let clipped = crate::test_support::wait_until("screen count must complete", || { complete(&r); presenter.screen_check_result().ok_or(()) }).unwrap();
        assert_eq!(clipped, outside, "{codes:?}");
        assert!(!presenter.check_screen(&r), "the counted view is current");
        presenter.set_screen_check(&r, Some(crate::ScreenCheck { mark: true, ..check }));
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target_view, view([256; 2]), [0.; 4]).unwrap();
        let marked = crate::layer_tests::page_bytes(&r, &target);
        let i = (16 * 256 + 16) * 4;
        if outside {
            close(&marked[i..i + 4], mark, "marked clipped color");
        } else {
            assert_eq!(marked, plain, "colors on the screen stay unmarked");
        }
    }
    let mut presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::DisplayP3).unwrap();
    presenter.set_screen_check(&r, Some(crate::ScreenCheck { from_view: None, surface_clips: false, bounded: true, mark: true }));
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target_view, view([256; 2]), [0.; 4]).unwrap();
    assert!(!presenter.check_screen(&r), "an unknown screen gamut is never counted");
}

#[test]
fn a_screen_count_answers_only_for_the_proof_it_counted() {
    use layer_color::screen::Chromaticities;
    use layer_core::color::ProofRecipe;
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::DisplayP3, depth: SampleDepth::U16 }).unwrap();
    frame(&mut r, &mut source(RgbSpace::DisplayP3, [0, 65535, 0, 65535]));
    let [inside, outside] = [RgbSpace::Srgb, RgbSpace::DisplayP3].map(|space| std::sync::Arc::new(layer_color::ProofLut::build(
        RgbSpace::DisplayP3, &ProofRecipe::new("screen proof".into(), ColorProfile::Builtin(space)), || false).unwrap()));
    assert_eq!((inside.edge(), inside.space(), inside.dark_grid()), (outside.edge(), outside.space(), outside.dark_grid()));
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = texture(&r, format).create_view(&Default::default());
    let mut presenter = ViewportPresenter::for_surface(&r, format, SdrSurfaceColor::DisplayP3).unwrap();
    presenter.set_screen_check(&r, Some(crate::ScreenCheck {
        from_view: Some(Chromaticities::of(RgbSpace::Srgb).from_space(RgbSpace::DisplayP3)), surface_clips: true, bounded: true, mark: false }));
    let proof = |presenter: &mut ViewportPresenter, lut: &std::sync::Arc<layer_color::ProofLut>| {
        presenter.set_proof(&r, Some(lut.clone()), true, false).unwrap();
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target, view([256; 2]), [0.; 4]).unwrap();
    };
    let answer = |presenter: &mut ViewportPresenter| crate::test_support::wait_until("screen count must complete", || {
        complete(&r);
        match presenter.screen_check_result() {
            Some(result) => Ok(Some(result.unwrap())),
            None if !presenter.screen_check_busy() => Ok(None),
            None => Err(()),
        }
    });
    proof(&mut presenter, &inside);
    crate::test_support::wait_until("screen count was not admitted", || presenter.check_screen(&r).then_some(()).ok_or(()));
    assert_eq!(answer(&mut presenter), Some(false), "an sRGB proof fits an sRGB screen");
    proof(&mut presenter, &outside);
    assert!(presenter.check_screen(&r), "a replaced proof with equal options is counted again");
    assert_eq!(answer(&mut presenter), Some(true), "a Display P3 proof of P3 green exceeds an sRGB screen");
    proof(&mut presenter, &inside);
    assert!(presenter.check_screen(&r));
    proof(&mut presenter, &outside);
    assert_eq!(answer(&mut presenter), None, "a count of the replaced proof is not its answer");
    assert!(presenter.check_screen(&r), "the current proof is counted after a superseded count");
    assert_eq!(answer(&mut presenter), Some(true));
}

#[test]
fn native_paint_thumbnail_converts_the_same_color_as_export() {
    use layer_core::raster::*;
    for space in RgbSpace::ALL {
        let color = DocumentColor {
            space,
            depth: SampleDepth::U16,
        };
        let codes = [51000u16, 14000, 23000, 65535];
        let raw = codes
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
            .repeat(65536);
        let mut layer = document("native paint");
        paint_mut(&mut layer).raster = RasterRevision::backed(RasterData {
            tiles: [(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [0, 0],
                },
                RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &raw).unwrap()),
            )]
            .into(),
            watercolor: None,
        });
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        frame(&mut r, &mut layer);
        let thumbnail = crate::test_support::thumbnail(&mut r,7,ThumbnailTarget::Occurrence(owner(&layer))).bytes;
        close(
            &thumbnail[(16 * 32 + 16) * 4..][..4],
            bytes(linear(space, codes, RgbSpace::Srgb), 1.),
            "paint thumbnail",
        );
    }
}

#[test]
fn hdr_paint_and_photo_thumbnails_follow_the_sdr_rendition_without_clipping() {
    use layer_core::{color::hdr::SdrRendition, raster::*};
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F16 };
    let pixel = [4., 1., 0.25, 1.];
    let sample: Vec<_> = pixel.into_iter().flat_map(|v| layer_core::color::f16::from_f32(v).to_bits().to_le_bytes()).collect();
    let raw = sample.repeat(256 * 256);
    for retained in [false, true] {
        let mut layer = document("HDR thumbnail");
        if retained {
            let mut builder = SourceBuilder::new([256; 2], SourceInterpretation {
                channels: SourceChannels::Rgba, depth: SampleDepth::F16,
                profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false,
            }, 4 * 1024 * 1024).unwrap();
            for row in raw.as_chunks::<{ 256 * 8 }>().0 { builder.push_row(row).unwrap(); }
            paint_mut(&mut layer).base = Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
        } else {
            paint_mut(&mut layer).raster = RasterRevision::backed(RasterData {
                tiles: [(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] },
                    RasterTile::backed(TileBlob::encode(color.paint_descriptor(), &raw).unwrap()))].into(),
                watercolor: None,
            });
        }
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        frame(&mut r, &mut layer);
        let original = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
        for recipe in [SdrRendition::default(), SdrRendition { exposure: -2., ..Default::default() }, SdrRendition::default()] {
            r.set_ui_rendition(Some(recipe)).unwrap();
            let thumbnail = crate::test_support::thumbnail(&mut r,7,ThumbnailTarget::Occurrence(owner(&layer))).bytes;
            let expected = recipe.mapper(RgbSpace::Srgb, RgbSpace::Srgb).map_rgb(pixel[..3].try_into().unwrap());
            close(&thumbnail[(16 * 32 + 16) * 4..][..4], bytes(expected.map(f64::from), 1.), "HDR thumbnail");
        }
        assert_eq!(crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)), original);
    }
}

#[test]
fn zero_coverage_export_and_navigator_return_black_without_mutating_the_artwork() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    })
    .unwrap();
    frame(&mut r, &mut source(RgbSpace::Srgb, [65535; 4]));
    let artwork = r.readback_srgb_rgba8().unwrap();
    // Unassociated export is undefined at zero coverage. Even if a custom
    // effect leaves hidden RGB, the output boundary must emit canonical zero.
    let texture = crate::test_support::document_texture(&r);
    assert_eq!(texture.format(), wgpu::TextureFormat::Rgba32Float);
    let pixel = [0.7f32, -0.1, 1.5, 0.].into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
    let input = pixel.repeat(256 * 256);
    r.queue.write_texture(
        texture.as_image_copy(),
        &input,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(256 * pixel.len() as u32),
            rows_per_image: Some(256),
        },
        texture.size(),
    );
    // Exercise the unassociated output boundary with deliberately hidden
    // RGB. Exact artwork readback must ignore the corrupted display cache.
    let encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let view = texture.create_view(&Default::default());
    let binding = create_texture_bind_group(&r.device, &r.float_texture_layout, &view, &r.sampler, "hidden RGB output oracle");
    let (tx, rx) = std::sync::mpsc::channel();
    r.submit_ui_readback(encoder, &binding, [1; 2], 42, move |image| {
        tx.send(image).unwrap();
    });
    complete(&r);
    assert!(rx.recv().unwrap().unwrap().bytes.iter().all(|v| *v == 0));
    assert_eq!(r.readback_srgb_rgba8().unwrap(), artwork);
    assert_eq!(
        crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)),
        input
    );
}

#[test]
fn proof_view_matches_cpu_and_never_changes_artwork_or_export() {
    use layer_core::color::ProofRecipe;
    check_proof_view(&ProofRecipe::new("sRGB proof".into(), ColorProfile::Builtin(RgbSpace::Srgb)));
}

#[test]
#[ignore = "local licensed CMYK profile in LAYER_GPU_PROOF_PROFILE"]
fn proof_shadow_grid_matches_cpu_and_never_changes_artwork_or_export() {
    use layer_core::color::{ProofRecipe, RenderingIntent};
    let profile = ColorProfile::Icc(std::fs::read(std::env::var_os("LAYER_GPU_PROOF_PROFILE").unwrap()).unwrap().into());
    let mut recipe = ProofRecipe::new("CMYK saturation".into(), profile);
    recipe.conversion.intent = RenderingIntent::Saturation;
    recipe.simulate_black_ink = false;
    let lut = layer_color::ProofLut::build(RgbSpace::ProPhoto, &recipe, || false).unwrap();
    assert!(lut.dark_grid(), "this fixture exercises the refined shadow grid");
    check_proof_view(&recipe);
}


#[cfg(target_os = "windows")]
#[test]
#[ignore = "Requires a hardware D3D12 adapter; functional pixel comparison, not performance"]
fn d3d12_proof_view_matches_cpu_without_changing_artwork_or_export() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    })).unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    assert_ne!(adapter.get_info().device_type, wgpu::DeviceType::Cpu);
    eprintln!("D3D12 proof adapter: {:?}", adapter.get_info());
    let features = adapter.features() & (wgpu::Features::FLOAT32_FILTERABLE
        | wgpu::Features::FLOAT32_BLENDABLE | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        ..Default::default()
    })).unwrap();
    let recipe = layer_core::color::ProofRecipe::new("sRGB proof".into(), ColorProfile::Builtin(RgbSpace::Srgb));
    check_proof_renderer(&recipe, |color| {
        WgpuRasterizer::native_capture_on_gpu(adapter.clone(), device.clone().into(), queue.clone(), color).unwrap()
    });
}

fn check_proof_view(recipe: &layer_core::color::ProofRecipe) {
    check_proof_renderer(recipe, |color| WgpuRasterizer::new_native_headless(color).unwrap());
}
fn check_proof_renderer(recipe: &layer_core::color::ProofRecipe, renderer: impl Fn(DocumentColor) -> WgpuRasterizer) {
    for space in RgbSpace::ALL {
        let lut = Arc::new(layer_color::ProofLut::build(space, recipe, || false).unwrap());
        for depth in [SampleDepth::U8, SampleDepth::U16] {
            let mut r = renderer(DocumentColor { space, depth });
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let target = texture(&r, format);
            let target_view = target.create_view(&Default::default());
            for surface in [SdrSurfaceColor::Srgb, SdrSurfaceColor::DisplayP3] {
                let mut presenter = ViewportPresenter::for_surface(&r, format, surface).unwrap();
                // Exercise every tetrahedral order, tied fractions, endpoints
                // and coverage. The shader deliberately avoids dynamic indices.
                for codes in [[63124, 2917, 23000, 0], [32768, 23111, 11300, 1],
                    [432, 893, 200, 17000], [61111, 51222, 9999, 65535], [30000; 4],
                    [1234, 23456, 54321, 65535], [1234, 54321, 23456, 65535],
                    [23456, 1234, 54321, 65535], [23456, 54321, 1234, 65535],
                    [54321, 1234, 23456, 65535], [54321, 23456, 1234, 65535],
                    [1234, 1234, 54321, 65535], [1234, 54321, 1234, 65535],
                    [54321, 1234, 1234, 65535], [0, 0, 0, 65535], [65535; 4]] {
                    frame(&mut r, &mut source(space, codes));
                    let raw = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
                    let exported = r.readback_srgb_rgba8().unwrap();
                    let alpha = codes[3] as f32 / 65535.;
                    let input = std::array::from_fn(|i| if i == 3 { alpha }
                        else { space.decode(codes[i] as f64 / 65535.) as f32 * alpha });
                    for (proof, warning) in [(false, false), (true, false), (true, true), (false, true), (false, false)] {
                        presenter.set_proof(&r, Some(lut.clone()), proof, warning).unwrap();
                        pollster::block_on(presenter.prepare(&r)).unwrap();
                        presenter.present(&r, &target_view, view([256; 2]), [0.; 4]).unwrap();
                        let actual = crate::layer_tests::page_bytes(&r, &target);
                        let expected = apply_proof(&lut, input, proof, warning);
                        let expected = rgb::apply(space.linear_transform(surface.primaries()),
                            [expected[0] as f64, expected[1] as f64, expected[2] as f64])
                            .map(|v| v + (1. - alpha as f64));
                        let i = (16 * 256 + 16) * 4;
                        close(&actual[i..i+4], bytes(expected, 1.), "CPU/GPU proof parity");
                        assert_eq!(r.readback_srgb_rgba8().unwrap(), exported, "proof must not reach export");
                        assert_eq!(crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)), raw);
                    }
                }
            }
        }
    }
}

#[test]
fn hdr_presentation_mapping_reference_white_and_mapped_proof_match_cpu() {
    check_hdr_renderer(|color| WgpuRasterizer::new_native_headless(color).unwrap());
}
fn check_hdr_renderer(mut make: impl FnMut(DocumentColor) -> WgpuRasterizer) {
    use layer_core::color::{hdr::SdrRendition, ProofRecipe};
    for depth in [SampleDepth::F16, SampleDepth::F32] {
    for space in [RgbSpace::Srgb, RgbSpace::ProPhoto] {
        let mut r=make(DocumentColor{space,depth});
        let lut=Arc::new(layer_color::ProofLut::build(space,&ProofRecipe::new("SDR proof".into(),ColorProfile::Builtin(RgbSpace::Srgb)),||false).unwrap());
        let target=texture(&r,wgpu::TextureFormat::Rgba32Float);
        let output=target.create_view(&Default::default());
        for p in [[1.,1.,1.,1.],[8.,0.,0.,1.],[0.,0.,16.,1.],[8.,2.,-0.125,1.],[32.,4.,1.,0.5],[1.,1.,1.,1./65536.],[0.;4]] {
            let bits=layer_core::color::hdr::encode_pixel(p).unwrap();
            let p=layer_core::color::hdr::decode_pixel(bits).unwrap();
            let mut builder=SourceBuilder::new([256;2],SourceInterpretation{channels:SourceChannels::Rgba,depth,profile:ColorProfile::Builtin(space),profile_assumed:false},8*1024*1024).unwrap();
            let row=if depth == SampleDepth::F16 { bits.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>() } else { p.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>() }.repeat(256);
            for _ in 0..256 {builder.push_row(&row).unwrap();}
            let mut layer=document("HDR reference");paint_mut(&mut layer).base=Some(layer_core::authored::PaintBase::new((Arc::new(builder.finish().unwrap())).into()));
            frame(&mut r,&mut layer);
            let original=crate::layer_tests::page_bytes(&r,crate::test_support::document_texture(&r));
            for surface in [SdrSurfaceColor::ExtendedLinearSrgb, SdrSurfaceColor::ExtendedSrgb, SdrSurfaceColor::WindowsScrgb, SdrSurfaceColor::Bt2100Pq] {
            let mut presenter=ViewportPresenter::for_surface(&r,wgpu::TextureFormat::Rgba32Float,surface).unwrap();
            let mut capture=ViewportPresenter::for_surface(&r,wgpu::TextureFormat::Rgba32Float,surface).unwrap();
            for recipe in [SdrRendition::default(),SdrRendition{balance:-1.,contrast:0.5,..Default::default()},SdrRendition{balance:1.,contrast:2.,exposure:1.3,highlight_color:0.8,..Default::default()},SdrRendition{highlight_color:1.,headroom:4.,..Default::default()}] {
                for headroom in [1.,4.] {
                    for compositor in [false, true] {
                        if compositor && (!matches!(surface, SdrSurfaceColor::Bt2100Pq | SdrSurfaceColor::ExtendedSrgb) || headroom != 1.) {continue;}
                        for proof in [false,true] {
                            if compositor {presenter.set_compositor_hdr_view(&r,recipe).unwrap();}
                            else {presenter.set_hdr_view(&r,Some(recipe),headroom).unwrap();}
                            presenter.set_proof(&r,Some(lut.clone()),proof,false).unwrap();
                            // Retained captures share proof buffers. HDR uniforms must
                            // still update when the proof inheritance shortcut applies.
                            capture.inherit_proof(&r,&presenter);
                            pollster::block_on(capture.prepare(&r)).unwrap();
                            capture.present(&r,&output,view([256; 2]),[0.;4]).unwrap();
                            let mut expected=if compositor && !proof {[p[0]*p[3],p[1]*p[3],p[2]*p[3],p[3]]}
                            else if headroom==1. || proof {recipe.mapper(space,if proof {space} else {RgbSpace::Srgb}).map_premultiplied([p[0]*p[3],p[1]*p[3],p[2]*p[3],p[3]])}
                            else {layer_core::color::hdr::map_display_premultiplied([p[0]*p[3],p[1]*p[3],p[2]*p[3],p[3]],headroom)};
                            if proof {expected=apply_proof(&lut,expected,true,false);}
                            let rgb=if headroom==1. && !proof && !compositor {[expected[0],expected[1],expected[2]].map(f64::from)} else {rgb::apply(space.linear_transform(RgbSpace::Srgb),[expected[0],expected[1],expected[2]].map(f64::from))};
                            let expected=rgb.map(|v|v+1.*(1.-f64::from(p[3])));
                            let expected = if surface == SdrSurfaceColor::WindowsScrgb { expected.map(|v| v*2.5375) }
                            else if surface == SdrSurfaceColor::ExtendedLinearSrgb { expected }
                            else if surface == SdrSurfaceColor::ExtendedSrgb { expected.map(|v| v.signum()*if v.abs()<=0.0031308 {12.92*v.abs()} else {1.055*v.abs().powf(1./2.4)-0.055}) }
                            else { rgb::apply(layer_core::color::hdr::srgb_to_bt2020(), expected).map(|v| layer_core::color::hdr::pq_encode((v*203.).clamp(0.,10000.))) };
                            let bytes=crate::layer_tests::page_bytes(&r,&target);let i=(16*256+16)*16;
                            // PQ encode/decode uses hardware Float32 powers. The independent
                            // Float64 oracle permits 0.00015 linear SDR; scRGB scales by
                            // 203/80. Both tolerances remain well below one 8-bit code.
                            let tolerance=if headroom==1. || proof {if surface==SdrSurfaceColor::WindowsScrgb{0.0004}else if surface==SdrSurfaceColor::ExtendedLinearSrgb{0.00015}else{0.00008}}else{0.};
                            for c in 0..3 {let actual=f32::from_le_bytes(bytes[i+c*4..i+c*4+4].try_into().unwrap()) as f64;assert!((actual-expected[c]).abs()<=tolerance+2e-6+expected[c].abs()*2e-5,"{space:?} {p:?} {recipe:?} headroom={headroom} proof={proof}: {actual} != {}",expected[c]);}
                            assert_eq!(crate::layer_tests::page_bytes(&r,crate::test_support::document_texture(&r)),original);
                        }
                    }
                }
            }
            }
        }
    }
}
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "Requires hardware D3D12; functional HDR/SDR pixel oracle, not display acceptance"]
fn d3d12_hdr_float16_float32_display_switching_and_proof_match_cpu() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default()
    })).unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    assert_ne!(adapter.get_info().device_type, wgpu::DeviceType::Cpu);
    eprintln!("D3D12 HDR adapter: {:?}", adapter.get_info());
    let features = adapter.features() & (wgpu::Features::FLOAT32_FILTERABLE
        | wgpu::Features::FLOAT32_BLENDABLE | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        ..Default::default()
    })).unwrap();
    check_hdr_renderer(|color| WgpuRasterizer::native_capture_on_gpu(adapter.clone(),device.clone().into(),queue.clone(),color).unwrap());
}

#[test]
fn local_sdr_spatial_guide_matches_cpu_and_preserves_master() {
    use layer_core::color::{
        ProofRecipe,
        hdr::{LocalToneBuilder, SdrRendition},
    };
    for space in [RgbSpace::Srgb, RgbSpace::ProPhoto] {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
            space,
            depth: SampleDepth::F16,
        })
        .unwrap();
        let mut source = SourceBuilder::new(
            [256; 2],
            SourceInterpretation {
                channels: SourceChannels::Rgba,
                depth: SampleDepth::F16,
                profile: ColorProfile::Builtin(space),
                profile_assumed: false,
            },
            8 * 1024 * 1024,
        )
        .unwrap();
        let mut analysis = LocalToneBuilder::new([256; 2], space).unwrap();
        let mut pixels = Vec::new();
        for y in 0..256 {
            let mut row = Vec::new();
            let mut values = Vec::new();
            for x in 0..256 {
                let v = if x < 128 { 0.03 } else { 12. }
                    * if (x / 4 + y / 4) % 2 == 0 { 0.8 } else { 1.2 };
                let a = if y < 128 { 1. } else { 0.5 };
                let bits = layer_core::color::hdr::encode_pixel([v, v * 0.7, v * 0.4, a]).unwrap();
                let p = layer_core::color::hdr::decode_pixel(bits).unwrap();
                values.push([p[0] * a, p[1] * a, p[2] * a, a]);
                row.extend(bits.into_iter().flat_map(u16::to_le_bytes));
            }
            source.push_row(&row).unwrap();
            analysis.push(&values).unwrap();
            pixels.extend(values);
        }
        let guide = Arc::new(analysis.finish(|| false).unwrap());
        let mut layer = document("Local tone reference");
        paint_mut(&mut layer).base = Some(layer_core::authored::PaintBase::new((Arc::new(source.finish().unwrap())).into()));
        frame(&mut r, &mut layer);
        let original = crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r));
        let lut = Arc::new(
            layer_color::ProofLut::build(
                space,
                &ProofRecipe::new("SDR proof".into(), ColorProfile::Builtin(RgbSpace::Srgb)),
                || false,
            )
            .unwrap(),
        );
        let target = texture(&r, wgpu::TextureFormat::Rgba32Float);
        let output = target.create_view(&Default::default());
        let mut presenter = ViewportPresenter::for_surface(
            &r,
            wgpu::TextureFormat::Rgba32Float,
            SdrSurfaceColor::WindowsScrgb,
        )
        .unwrap();
        presenter
            .set_gpu_local_tone_guide(&r, Some(Arc::new(crate::local_tone::GpuToneGuide::from_cpu(&r, &guide))))
            .unwrap();
        let mut capture = ViewportPresenter::for_surface(
            &r,
            wgpu::TextureFormat::Rgba32Float,
            SdrSurfaceColor::WindowsScrgb,
        )
        .unwrap();
        for (contrast, balance) in [(0.5, 0.), (1., 0.), (2., 0.), (1., -1.), (1., 1.), (0.5, -1.), (2., 1.)] {
            let recipe = SdrRendition {
                contrast,
                balance,
                headroom: guide.peak.log2().max(0.),
                highlight_color: 0.3,
                ..Default::default()
            };
            for headroom in [1., 4.] {
                for proof in [false, true] {
                    presenter.set_hdr_view(&r, Some(recipe), headroom).unwrap();
                    presenter
                        .set_proof(&r, Some(lut.clone()), proof, false)
                        .unwrap();
                    capture.inherit_proof(&r, &presenter);
                    pollster::block_on(capture.prepare(&r)).unwrap();
                    capture.present(&r, &output, view([256; 2]), [0.; 4]).unwrap();
                    let actual = crate::layer_tests::page_bytes(&r, &target);
                    for (x, y) in [(30, 30), (126, 45), (129, 170), (203, 211)] {
                        let p = pixels[y * 256 + x];
                        let mut expected = if headroom == 1. || proof {
                            recipe.mapper(space, if proof {space} else {RgbSpace::Srgb})
                                .map_local_premultiplied(p,[x as f32+0.5,y as f32+0.5],&guide)
                        } else {
                            layer_core::color::hdr::map_display_premultiplied(p, headroom)
                        };
                        if proof {
                            expected = apply_proof(&lut, expected, true, false);
                        }
                        let rgb = if headroom == 1. && !proof {
                            [expected[0], expected[1], expected[2]].map(f64::from)
                        } else {
                            rgb::apply(
                                space.linear_transform(RgbSpace::Srgb),
                                [expected[0], expected[1], expected[2]].map(f64::from),
                            )
                        };
                        for (c,&component) in rgb[..3].iter().enumerate() {
                            let i = (y * 256 + x) * 16 + c * 4;
                            let value =
                                f32::from_le_bytes(actual[i..i + 4].try_into().unwrap()) as f64;
                            let checker=if (x/16+y/16)%2==0 {1.}else{RgbSpace::Srgb.decode(0.8)};
                            let expected = (component + checker * (1. - p[3] as f64)) * 2.5375;
                            assert!(
                                (value - expected).abs() < 0.0005,
                                "{space:?} {x},{y} contrast={contrast} balance={balance} proof={proof} headroom={headroom}: {value} vs {expected}"
                            );
                        }
                    }
                }
            }
            assert_eq!(
                crate::layer_tests::page_bytes(&r, crate::test_support::document_texture(&r)),
                original
            );
        }
    }
}

#[test]
fn surface_quantization_matches_every_code_with_independent_spatial_noise() {
    use crate::tests::native_effects::{empty_document,insert_source};
    let size=[256,64];
    let color=DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U16};
    let codes=|x:u32,y:u32| {
        let phase=if y<32 {0.} else {(y%3+1) as f64*0.25};
        [x,255-x,(x+83)%256].map(|v|(f64::from(v)+phase).min(255.))
    };
    let image=crate::test_support::depth_source(size,SampleDepth::F32,RgbSpace::Srgb,1024*1024,|x,y| {
        let rgb=codes(x,y).map(|code|RgbSpace::Srgb.decode(code/255.) as f32);
        [rgb[0],rgb[1],rgb[2],1.]
    });
    let mut document=empty_document(size,color);
    insert_source(&mut document,"all quantized codes",image);
    let mut r=WgpuRasterizer::new_native_headless(color).unwrap();
    let camera=crate::test_support::view(size);
    let hash=|mut v:u32| {
        v=(v^(v>>16)).wrapping_mul(0x7feb352d);
        v=(v^(v>>15)).wrapping_mul(0x846ca68b);
        v^(v>>16)
    };
    for (blend_space,format) in [layer_core::BlendSpace::Linear,layer_core::BlendSpace::Perceptual].into_iter().flat_map(|space|[wgpu::TextureFormat::Rgba8UnormSrgb,wgpu::TextureFormat::Bgra8UnormSrgb,wgpu::TextureFormat::Rgba8Unorm,wgpu::TextureFormat::Bgra8Unorm].map(|format|(space,format))) {
        crate::test_support::submit_settled(&mut r, FramePacket {view:camera,reset_layers:true,blend_space,..crate::test_support::packet(document.scene(),size)});
        let (texture,target)=crate::create_target(r.device(),size,format,"every quantized code");
        let mut presenter=ViewportPresenter::for_surface(&r,format,SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r,&target,camera,[0.;4]).unwrap();
        for (i,pixel) in crate::layer_tests::page_bytes(&r,&texture).as_chunks::<4>().0.iter().enumerate() {
            let x=i as u32%size[0];let y=i as u32/size[0];
            let seed=x.wrapping_mul(0x9e3779b9).wrapping_add(y.wrapping_mul(0x85ebca6b)).wrapping_add(0x3c6ef372);
            let noise=((hash(seed)&65535) as f32+(hash(seed^0xa511e9b3)&65535) as f32+1.)/65536.-1.;
            let order=if matches!(format,wgpu::TextureFormat::Bgra8UnormSrgb|wgpu::TextureFormat::Bgra8Unorm) {[2,1,0]}else{[0,1,2]};
            for (channel,code) in codes(x,y).into_iter().enumerate() {
                let expected=if code==0. || code==255. {code}else{(code+f64::from(noise)).clamp(0.,255.).round()} as u8;
                assert_eq!(pixel[order[channel]],expected,"{blend_space:?} {format:?} pixel ({x},{y}) channel {channel} code {code}");
            }
            assert_eq!(pixel[3],255);
        }
    }
}

#[test]
fn surface_triangular_quantization_is_phase_stable_and_format_aware() {
    use layer_core::color::{ColorProfile,DocumentColor,SampleDepth,RgbSpace,source::{SourceBuilder,SourceInterpretation,SourceChannels}};
    use crate::tests::native_effects::{empty_document,insert_source};
    let mut r=crate::WgpuRasterizer::new_native_headless(DocumentColor {space:RgbSpace::Srgb,depth:SampleDepth::U16}).unwrap();
    let above_white = f32::from_bits(1f32.to_bits() + 1);
    let above_white_code = RgbSpace::Srgb.encode(f64::from(above_white)) * 255.;
    assert_eq!(RgbSpace::Srgb.decode(above_white_code / 255.) as f32, above_white);
    for format in [wgpu::TextureFormat::Rgba8UnormSrgb,wgpu::TextureFormat::Bgra8UnormSrgb,wgpu::TextureFormat::Rgba8Unorm,wgpu::TextureFormat::Bgra8Unorm,wgpu::TextureFormat::Rgba16Float] {
        for scale in [1.,0.25,0.125,2.] {
            let size=[(512.*scale) as u32,(256.*scale) as u32];
            let camera=layer_render::ViewState {width_px:size[0],height_px:size[1],document_to_surface:[scale,0.,0.,scale,0.,0.]};
            for (code,alpha) in [(255.,1.),(above_white_code,1.),(0.,1.),(100.,1.),(100.25,1.),(100.5,1.),(100.75,1.),(100.25,0.5),(100.25,0.),(-100.,1.),(510.,1.),(255.*1e10,1.)] {
                let encoded=code/255.;let linear=RgbSpace::Srgb.decode(encoded) as f32;
                let interpretation=SourceInterpretation {channels:SourceChannels::Rgba,depth:SampleDepth::F32,profile:ColorProfile::Builtin(RgbSpace::Srgb),profile_assumed:false};
                let mut builder=SourceBuilder::new([512,256],interpretation,16*1024*1024).unwrap();
                let pixel:Vec<u8>=[linear,linear,linear,alpha].into_iter().flat_map(f32::to_le_bytes).collect();let row=pixel.repeat(512);
                for _ in 0..256 {builder.push_row(&row).unwrap();}
                let mut document=empty_document([512,256],r.document_color());
                insert_source(&mut document,"continuous gray",std::sync::Arc::new(builder.finish().unwrap()));
                crate::test_support::submit_settled(&mut r, crate::FramePacket {view:camera,..crate::test_support::packet(document.scene(),[512,256])});
                let target=crate::create_target(r.device(),size,format,"quantization oracle surface").0;
                let mut presenter=crate::ViewportPresenter::for_surface(&r,format,crate::SdrSurfaceColor::Srgb).unwrap();
                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter.present(&r,&target.create_view(&Default::default()),camera,[0.,0.,0.,1.]).unwrap();
                let first=crate::layer_tests::page_bytes(&r,&target);
                let continuous_target=crate::create_target(r.device(),size,wgpu::TextureFormat::Rgba32Float,"continuous display quantization control").0;
                let mut continuous_presenter=crate::ViewportPresenter::for_surface(&r,wgpu::TextureFormat::Rgba32Float,crate::SdrSurfaceColor::Srgb).unwrap();
                pollster::block_on(continuous_presenter.prepare(&r)).unwrap();
                continuous_presenter.present(&r,&continuous_target.create_view(&Default::default()),camera,[0.,0.,0.,1.]).unwrap();
                let continuous=crate::layer_tests::page_bytes(&r,&continuous_target);
                let continuous_code=f64::from(f32::from_le_bytes(continuous[16..20].try_into().unwrap()))*255.;

                pollster::block_on(presenter.prepare(&r)).unwrap();
                presenter.present(&r,&target.create_view(&Default::default()),camera,[0.,0.,0.,1.]).unwrap();
                assert_eq!(first,crate::layer_tests::page_bytes(&r,&target),"surface noise must be spatially deterministic");
                if code==100.25 && alpha==1. && scale==1. {
                    let border_size=[size[0]+16,size[1]+16];
                    let border=crate::create_target(r.device(),border_size,format,"unmodified UI surround").0;
                    let border_camera=layer_render::ViewState {width_px:border_size[0],height_px:border_size[1],document_to_surface:[1.,0.,0.,1.,8.,8.]};
                    pollster::block_on(presenter.prepare(&r)).unwrap();
                    presenter.present(&r,&border.create_view(&Default::default()),border_camera,[0.2,0.3,0.4,1.]).unwrap();
                    let bytes=crate::layer_tests::page_bytes(&r,&border);let stride=if format==wgpu::TextureFormat::Rgba16Float {8}else{4};
                    for y in 1..7 {for x in 1..7 {let index=(y*border_size[0] as usize+x)*stride;assert_eq!(&bytes[index..index+stride],&bytes[stride..stride*2],"UI surround must remain spatially constant");}}
                }
                if format==wgpu::TextureFormat::Rgba16Float {
                    let samples:Vec<_>=first.as_chunks::<8>().0.iter().map(|p|u16::from_le_bytes(p[..2].try_into().unwrap())).collect();
                    assert!(samples.iter().all(|p|p&0x7c00!=0x7c00),"floating output must remain finite");
                    if alpha==1. {assert!(samples.iter().all(|p|*p==samples[0]),"float surface must not add quantization noise");}
                    continue;
                }
                let mut samples=Vec::new();
                for y in 1..size[1]-1 {for x in 1..size[0]-1 {
                    let p=&first[((y*size[0]+x)*4) as usize..][..4];assert_eq!(p[3],255);samples.push(f64::from(p[0]));
                }}
                if code<=0. || code>=255. {let clamped=code.clamp(0.,255.);assert!(samples.iter().all(|v|*v==clamped),"{format:?} scale{scale} code{code} continuous{continuous_code} range{:?}",samples.iter().fold([f64::INFINITY,f64::NEG_INFINITY],|[a,b],v|[a.min(*v),b.max(*v)]));continue;}
                if alpha!=1. {
                    let mut errors:[Vec<f64>;2]=std::array::from_fn(|_|Vec::new());
                    for y in 1..size[1]-1 {for x in 1..size[0]-1 {
                        let parity=(((x as f32+0.5)/scale/16.).floor() as usize+((y as f32+0.5)/scale/16.).floor() as usize)%2;
                        let checker=if parity==0 {1.}else{RgbSpace::Srgb.decode(0.8)};
                        let expected=RgbSpace::Srgb.encode(f64::from(linear)*f64::from(alpha)+checker*(1.-f64::from(alpha)))*255.;
                        errors[parity].push(f64::from(first[((y*size[0]+x)*4) as usize])-expected);
                    }}
                    for values in &errors {
                        let mean=values.iter().sum::<f64>()/values.len() as f64;
                        let variance=values.iter().map(|v|(v-mean).powi(2)).sum::<f64>()/values.len() as f64;
                        if alpha==0. {assert!(variance<1e-12);assert!(mean.abs()<0.501);}
                        else {assert!(mean.abs()<0.035,"partial-alpha bias{mean}");assert!((0.20..0.30).contains(&variance),"partial-alpha variance{variance}");}
                    }
                    continue;
                }
                let mean=samples.iter().sum::<f64>()/samples.len() as f64;
                let variance=samples.iter().map(|v|(v-mean).powi(2)).sum::<f64>()/samples.len() as f64;
                println!("PRESENT_TPDF {format:?} scale{scale} code{code} continuous{continuous_code} mean{mean} variance{variance}");
                assert!((mean-continuous_code).abs()<0.035);
                assert!((0.20..0.30).contains(&variance),"{format:?} scale{scale} phase{} variance{variance}",code.fract());
                assert!(samples.iter().all(|v|(*v-code).abs()<1.51));
            }
        }
    }
}

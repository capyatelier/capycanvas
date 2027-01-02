use super::*;
use crate::test_support::packet;
use crate::{ViewportPresenter, WgpuRasterizer};
use layer_core::authored::*;
use std::sync::Arc;
use layer_render::{FramePacket, ViewState};

#[path = "../../ctk-runtime/tests/support/count_allocations.rs"]
mod allocations;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
impl BackdropBlur {
    pub(crate) fn new(device: &crate::PipelineDevice, format: wgpu::TextureFormat) -> Self { Self::from_recipes(device, format, &Recipes::new(device, format, crate::SdrSurfaceColor::Srgb)) }
    fn interiors(&self) -> &[(PixelRect, InteriorFill)] { &self.interiors }
    pub(crate) fn cache_texture(&self) -> Option<wgpu::Texture> {
        self.rail_cache.as_ref().map(|(tex, _)| tex.clone()).or_else(|| self.cache.as_ref().map(|(tex, _)| tex.clone()))
    }
}

fn texture(r: &WgpuRasterizer, size: [u32; 2]) -> wgpu::Texture {
    crate::create_target(r.device(), [size[0], size[1]], FORMAT, "backdrop test surface").0
}

fn view(size: [u32; 2], x: f32) -> ViewState {
    ViewState {
        width_px: size[0],
        height_px: size[1],
        document_to_surface: [1., 0., 0., 1., x, 0.],
    }
}

fn document(size: [u32; 2]) -> WgpuRasterizer {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut artwork=Artwork::new([size[0]/2,size[1]]).unwrap();
    crate::test_support::add_paint(&mut artwork,"backdrop",[size[0]/2,size[1]]);
    let index=Arc::new(SceneIndex::build(&artwork).unwrap());
    crate::test_support::submit_settled(&mut r, FramePacket {
        view: view(size, 0.),
        reset_layers: true,
        ..packet(SceneView::new(&artwork,&index),[size[0]/2,size[1]])
    });
    r
}

fn present(r: &WgpuRasterizer, presenter: &mut ViewportPresenter, surface: &wgpu::Texture, x: f32) -> Vec<u8> {
    pollster::block_on(presenter.prepare(r)).unwrap();
    let size = [surface.width(), surface.height()];
    presenter.present(r, &surface.create_view(&Default::default()), view(size, x), [0., 0., 0., 1.]).unwrap();
    crate::layer_tests::page_bytes(r, surface)
}

fn region(bounds: [f32; 4], radii: [f32; 4]) -> BackdropRegion {
    BackdropRegion { bounds, radii, shape: BackdropRegion::SQUIRCLE, ..Default::default() }
}

const PROBED: [f32; 4] = [0.6, 1., 0., 0.];
const SURROUND_ONLY: [f32; 4] = [0.6, 3., 0., 0.];

#[test]
fn glass_blurs_only_inside_rounded_regions() {
    let size = [256, 128];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let raw = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[region([64., 32., 128., 64.], [16.; 4])], Default::default(), false);
    let glass = present(&r, &mut presenter, &surface, 0.);
    let at = |bytes: &[u8], x: u32, y: u32| bytes[((y * 256 + x) * 4) as usize..][..4].to_vec();
    for (x, y) in [(10, 10), (200, 10), (70, 100), (65, 33), (190, 94)] {
        assert_eq!(at(&glass, x, y), at(&raw, x, y), "{x},{y}");
    }
    let row: Vec<u8> = (70..186).map(|x| at(&glass, x, 64)[0]).collect();
    assert!(row.windows(2).all(|w| w[0].abs_diff(w[1]) < 12), "smooth across the document edge: {row:?}");
    assert!(at(&glass, 100, 64)[0] < at(&raw, 100, 64)[0] && at(&glass, 160, 64)[0] > 0);
    assert!((70..186).all(|x| at(&glass, x, 64)[3] == 255), "glass keeps the surface opaque");
}

#[test]
fn faded_glass_blends_its_blur_and_arcs_blur_only_their_band() {
    let size = [256, 128];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let at = |bytes: &[u8], x: u32, y: u32| bytes[((y * 256 + x) * 4) as usize] as f32;
    let raw = present(&r, &mut presenter, &surface, 0.);
    let area = region([64., 32., 128., 64.], [16.; 4]);
    presenter.set_backdrop(&r, &[area], Default::default(), false);
    let full = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[area.with_strength(0.25)], Default::default(), false);
    let faded = present(&r, &mut presenter, &surface, 0.);
    let (raw_edge, full_edge) = (at(&raw, 125, 64), at(&full, 125, 64));
    assert!((raw_edge - full_edge).abs() > 20., "the edge blurs: {raw_edge} vs {full_edge}");
    let mixed = raw_edge + (full_edge - raw_edge) * 0.25;
    assert!((at(&faded, 125, 64) - mixed).abs() <= 2., "a quarter-strength region is a quarter blurred: {} vs {mixed}", at(&faded, 125, 64));
    let half = std::f32::consts::FRAC_PI_2;
    presenter.set_backdrop(&r, &[BackdropRegion::arc([128., 64.], 24., 12., -half, 2. * half)], Default::default(), false);
    let arc = present(&r, &mut presenter, &surface, 0.);
    for (x, y) in [(128, 40), (124, 40), (152, 64)] {
        assert!((at(&arc, x, y) - at(&full, x, y)).abs() <= 2. && (at(&arc, x, y) - at(&raw, x, y)).abs() > 8., "{x},{y} is on the band or its round cap");
    }
    for (x, y) in [(118, 40), (104, 64), (128, 64), (118, 88)] {
        assert_eq!(at(&arc, x, y), at(&raw, x, y), "{x},{y} is outside the band");
    }
}

#[test]
fn color_bubble_glass_covers_the_bump_and_fades_uniformly() {
    let r = document([256, 128]);
    let surface = texture(&r, [256, 128]);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let raw = present(&r, &mut presenter, &surface, 0.);
    let region = BackdropRegion::color_bubble([128., 48.], 28., 38., 10., 43f32.to_radians());
    presenter.set_backdrop(&r, &[region], Default::default(), false);
    let glass = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[region.with_strength(0.25)], Default::default(), false);
    let faded = present(&r, &mut presenter, &surface, 0.);
    let at = |bytes: &[u8], y: usize| bytes[(y * 256 + 128) * 4] as f32;
    for y in [25, 48, 70, 80, 90] {
        assert!((at(&glass, y) - at(&raw, y)).abs() > 12., "plate blurs at y={y}");
        assert!((at(&faded, y) - (at(&raw, y) * 0.75 + at(&glass, y) * 0.25)).abs() <= 2., "uniform fade at y={y}");
    }
    for y in [10, 15, 100, 110] { assert_eq!(at(&glass, y), at(&raw, y), "outside stays sharp at y={y}"); }
    for [x, y] in [[98, 52], [158, 52]] {
        let offset = (y * 256 + x) * 4;
        assert_eq!(&glass[offset..offset + 4], &raw[offset..offset + 4], "the gap beside the arc cap stays outside the plate");
    }
    let rotated = region.with_strength(0.4).rotated(1, [256., 128.]);
    assert_eq!(rotated.shape, [-1., 0.4, -1., 0.]);
    assert_eq!(rotated.rotated(3, [128., 256.]), region.with_strength(0.4));
}

#[test]
fn cached_blur_carries_its_presenter_encoding_across_equal_format_outputs() {
    let size = [64, 64];
    let raster = document(size);
    let format = wgpu::TextureFormat::Rgba16Float;
    let (target, view_target) = crate::create_target(raster.device(), size, format, "backdrop color state");
    for color in [crate::SdrSurfaceColor::DisplayP3, crate::SdrSurfaceColor::WindowsScrgb, crate::SdrSurfaceColor::Bt2100Pq] {
        let mut presenter = ViewportPresenter::for_surface(&raster, format, color).unwrap();
        presenter.set_backdrop(&raster, &[region([4., 4., 48., 48.], [4.; 4])], Default::default(), false);
        pollster::block_on(presenter.prepare(&raster)).unwrap();
        let surround = [0.2, 0.4, 0.7, 1.];
        presenter.present(&raster, &view_target, view(size, 256.), surround).unwrap();
        let expected = color.clear_color(format, surround).unwrap();
        let glass = crate::test_support::float_pixels(&raster, &target)[32 * 64 + 32];
        for (value, reference) in glass.into_iter().zip([expected.r, expected.g, expected.b, expected.a]) {
            assert!((f64::from(value) - reference).abs() < 0.002, "{color:?}: sampled glass {glass:?}, expected {expected:?}");
        }
    }
}

#[test]
fn cached_blur_is_reused_until_a_long_move() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let place = |presenter: &mut ViewportPresenter, x: f32| {
        presenter.set_backdrop(&r, &[region([x, 16., 64., 64.], [8.; 4])], Default::default(), false);
    };
    place(&mut presenter, 16.);
    present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [1, 0]);
    present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [1, 1], "an unchanged frame keeps the blur");
    place(&mut presenter, 40.);
    present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [1, 2], "a short move stays inside the slack");
    place(&mut presenter, 300.);
    present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [2, 2], "a long move recomputes");
}

#[test]
fn camera_motion_moves_the_cached_blur_between_refreshes() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &[region([200., 16., 64., 64.], [8.; 4])], Default::default(), false);
    present(&r, &mut presenter, &surface, 0.);
    for (x, frames) in [(4., [1, 1]), (8., [1, 2]), (12., [1, 3]), (16., [2, 3]), (20., [2, 4])] {
        present(&r, &mut presenter, &surface, x);
        assert_eq!(presenter.backdrop_frames(), frames, "camera frames reuse the moved blur and refresh every fourth at {x}");
    }
    present(&r, &mut presenter, &surface, 20.);
    assert_eq!(presenter.backdrop_frames(), [3, 4], "the first still frame recomputes the exact blur");
    present(&r, &mut presenter, &surface, 20.);
    assert_eq!(presenter.backdrop_frames(), [3, 5]);
    present(&r, &mut presenter, &surface, 180.);
    assert_eq!(presenter.backdrop_frames(), [4, 5], "a pan beyond the cached slack recomputes");
}

#[test]
fn a_short_move_from_rest_settles_to_the_exact_blur() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let glass = [region([200., 16., 64., 64.], [8.; 4])];
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &glass, Default::default(), false);
    present(&r, &mut presenter, &surface, 0.);
    present(&r, &mut presenter, &surface, 0.);
    assert!(!presenter.needs_present(&r, view(size, 0.), [0., 0., 0., 1.]), "the blur is at rest");
    present(&r, &mut presenter, &surface, 4.);
    assert_eq!(presenter.backdrop_frames(), [1, 2]);
    assert!(!presenter.needs_present(&r, view(size, 4.), [0., 0., 0., 1.]), "a moved blur leaves the next frame to the camera");
    let mut settled = Vec::new();
    for _ in 0..3 {
        if !presenter.backdrop_settling() { break; }
        settled = present(&r, &mut presenter, &surface, 4.);
    }
    assert_eq!(presenter.backdrop_frames()[0], 2, "the still frame after a reused move recomputes the exact blur");
    assert!(!presenter.backdrop_settling() && !presenter.needs_present(&r, view(size, 4.), [0., 0., 0., 1.]), "the settled blur stays idle");
    let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
    fresh.set_backdrop(&r, &glass, Default::default(), false);
    assert!(settled == present(&r, &mut fresh, &surface, 4.), "the settled glass matches a fresh blur");
}

#[test]
fn region_list_changes_repaint_only_added_and_removed_glass() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    let frame = |blur: &mut BackdropBlur| {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        let mut repaint = Vec::new();
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        blur.encode(&r, &mut encoder, &mut uploads, [512, 256], 0, layer_core::Affine::IDENTITY, [0, 0], false, Some(&[]), |_, _, _| {}, None, &mut repaint).unwrap();
        uploads.finish_raw(&encoder);
        r.queue().submit([encoder.finish()]);
        repaint
    };
    let panels = [region([0., 0., 96., 256.], [0.; 4]), region([416., 0., 96., 256.], [0.; 4])];
    let bar = region([160., 200., 192., 40.], [12.; 4]);
    let [left, right, shown] = [PixelRect::new(0, 0, 96, 256), PixelRect::new(416, 0, 512, 256), PixelRect::new(160, 200, 352, 240)];
    blur.set_regions(&[panels[0], panels[1], bar]);
    assert_eq!(frame(&mut blur), [left, right, shown]);
    assert_eq!(blur.frames(), [1, 0]);
    blur.set_regions(&panels);
    assert_eq!(frame(&mut blur), [shown], "hiding the bar leaves panel glass untouched");
    assert_eq!(blur.frames(), [1, 1], "the remaining panels keep their cached blur");
    blur.set_regions(&[panels[0], panels[1], bar]);
    assert_eq!(frame(&mut blur), [shown], "showing the bar repaints only the bar");
    assert_eq!(blur.frames(), [1, 2], "the unchanged backdrop keeps the bar's cached blur");
    blur.set_regions(&[bar, panels[1], panels[0]]);
    assert_eq!(frame(&mut blur), [], "reordering the same glass repaints nothing");
    blur.set_regions(&[panels[0], panels[1], region([160., 200., 192., 40.], [20.; 4])]);
    assert_eq!(frame(&mut blur), [shown], "a new shape with the same bounds repaints them once");
}

#[test]
fn zero_strength_regions_keep_blur_demand_without_composite_draws() {
    let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut blur=BackdropBlur::new(&r.device,FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    blur.set_regions(&[region([32.,16.,128.,96.],[18.;4]).with_strength(0.)]);
    let mut encoder=r.device().create_command_encoder(&Default::default());
    let mut uploads=crate::Uploads::new(&r.device,4096);
    let mut repaint=Vec::new();
    blur.encode(&r,&mut encoder,&mut uploads,[256,128],0,layer_core::Affine::IDENTITY,[0,0],false,None,|_, _, _|{},None,&mut repaint).unwrap();
    uploads.finish_raw(&encoder);
    r.queue().submit([encoder.finish()]);
    assert!(blur.cache.is_some() && blur.frames()[0]==1,"panel consumers retain a prepared backdrop");
    assert!(blur.edge_areas.is_empty(),"zero-alpha composites must not shade a bounding rectangle");
    assert!(blur.interiors().is_empty(),"blur demand is not an opaque occluder");
    assert!(!repaint.is_empty());
}

#[test]
fn opaque_contrast_pills_skip_the_artwork_under_their_straight_band() {
    let r=WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut blur=BackdropBlur::new(&r.device,FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    let pill=region([16.,8.,160.,48.],[24.;4]).with_contrast(LIGHT, PROBED);
    blur.set_regions(&[pill,region([200.,8.,48.,48.],[24.;4]).with_contrast(LIGHT, PROBED),pill.with_strength(0.5)]);
    let mut encoder=r.device().create_command_encoder(&Default::default());
    let mut uploads=crate::Uploads::new(&r.device,4096);
    blur.encode(&r,&mut encoder,&mut uploads,[256,128],0,layer_core::Affine::IDENTITY,[0,0],false,None,|_, _, _|{},None,&mut Vec::new()).unwrap();
    uploads.finish_raw(&encoder);
    r.queue().submit([encoder.finish()]);
    assert_eq!(blur.solid(),[PixelRect::new(41,10,151,54)],"only the opaque pill's straight band hides the artwork; the circle and the fading pill do not");
}

#[test]
fn a_round_contrast_pill_shows_its_body_across_the_band_that_skips_the_artwork() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let surround = [200u8, 40, 30].map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &[region([8., 8., 112., 48.], [24.; 4]).with_contrast(LIGHT, PROBED)], Default::default(), false);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
    let bytes = crate::layer_tests::page_bytes(&r, &surface);
    for (x, y) in [(32, 32), (33, 10), (94, 53), (95, 32), (64, 32)] {
        let got = &bytes[((y * size[0] + x) * 4) as usize..][..3];
        assert!(got.iter().zip([228, 73, 58]).all(|(g, w)| g.abs_diff(w) <= 2), "({x}, {y}): {got:?}");
    }
}

#[test]
fn glass_moved_over_a_window_corner_keeps_its_alpha_on_a_retained_target() {
    let size = [128, 64];
    let r = document(size);
    let corner = |retention, contrast: bool| {
        let surface = texture(&r, size);
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_target_retention(retention);
        presenter.set_corner_radius(12.);
        let mut bytes = Vec::new();
        for (frame, bounds) in [[8., 8., 112., 48.], [-24., 0., 112., 48.]].into_iter().enumerate() {
            let pill = region(bounds, [24.; 4]);
            let regions = [if contrast { pill.with_contrast(LIGHT, PROBED) } else { pill }, region([0., 0., 32., 32.], [2.; 4])];
            presenter.set_backdrop(&r, &regions[..=frame], Default::default(), false);
            bytes = present(&r, &mut presenter, &surface, 0.);
        }
        bytes[((2 * size[0] + 4) * 4) as usize..][..4].to_vec()
    };
    for contrast in [false, true] {
        let (kept, fresh) = (corner(crate::TargetRetention::Kept, contrast), corner(crate::TargetRetention::Discarded, contrast));
        assert!(kept.iter().zip(&fresh).all(|(k, f)| k.abs_diff(*f) <= 1), "contrast {contrast}: kept {kept:?}, fresh {fresh:?}");
    }
}

#[test]
fn glass_follows_a_new_surround() {
    let size = [256, 128];
    let r = document(size);
    let surface = texture(&r, size);
    let glass = [region([150., 32., 90., 64.], [16.; 4])];
    let show = |presenter: &mut ViewportPresenter, surround: [f32; 4]| {
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, 0.), surround).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let mut live = ViewportPresenter::for_renderer(&r, FORMAT);
    live.set_target_retention(crate::TargetRetention::Discarded);
    live.set_backdrop(&r, &glass, Default::default(), false);
    show(&mut live, [0.05, 0.05, 0.05, 1.]);
    let restyled = show(&mut live, [0.8, 0.8, 0.8, 1.]);
    let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
    fresh.set_target_retention(crate::TargetRetention::Discarded);
    fresh.set_backdrop(&r, &glass, Default::default(), false);
    assert!(restyled == show(&mut fresh, [0.8, 0.8, 0.8, 1.]), "glass over a new surround matches glass placed fresh");
}

fn paint_near_glass(r: &mut WgpuRasterizer, size: [u32; 2]) {
    let mut dab = crate::layer_tests::dab([0., 0., 0., 1.]);
    dab.center = layer_core::Point { x: 110., y: 64. };
    dab.radii = [8.; 2];
    let scene=r.artwork_frame.as_ref().unwrap().scene.clone();
    let target=scene.view().targets().find(|target|matches!(target,SourceTarget::Paint(_))).unwrap();
    let mut batch = crate::layer_tests::batch(target);
    batch.damage = layer_core::Rect { min: layer_core::Point { x: 100., y: 54. }, max: layer_core::Point { x: 120., y: 74. } };
    crate::test_support::submit_ready(r, FramePacket {
        view: view(size, 0.),
        dabs: &[dab],
        dab_batches: &[batch],
        composite_all: false,
        ..packet(scene.view(),[size[0]/2,size[1]])
    })
    .unwrap();
}

#[test]
fn local_refresh_matches_a_full_blur() {
    let size = [256, 128];
    let glass = [region([140., 32., 96., 64.], [12.; 4])];
    for style in [BackdropBlurStyle { levels: 3, offset: 2.9 }, BackdropBlurStyle::default(), BackdropBlurStyle { levels: 4, offset: 2.5 }] {
        let mut r = document(size);
        let surface = texture(&r, size);
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &glass, style, false);
        let before = present(&r, &mut presenter, &surface, 0.);
        paint_near_glass(&mut r, size);
        let local = present(&r, &mut presenter, &surface, 0.);
        assert_eq!(presenter.backdrop_frames(), [2, 0], "paint within reach refreshes the cached blur");
        let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
        fresh.set_backdrop(&r, &glass, style, false);
        let full = present(&r, &mut fresh, &surface, 0.);
        let worst = local.iter().zip(&full).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "{style:?}: local refresh differs from a full blur by {worst}");
        let at = |bytes: &[u8]| bytes[((64 * 256 + 144) * 4) as usize];
        assert!(at(&local) < at(&before), "{style:?}: the nearby dab darkens the glass");
    }
}

const LIGHT: [f32; 4] = [0.302748, 0.32, 0.32, 0.];
const DARK: [f32; 4] = [0.985383, -0.32, 0.32, 0.];

#[test]
fn contrast_glass_sets_its_body_from_the_backdrop_lightness() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    for (backdrop, rule, want) in [
        ([200, 40, 30], LIGHT, [228, 73, 58]),
        ([30, 40, 220], LIGHT, [97, 121, 248]),
        ([255, 255, 255], LIGHT, [255, 255, 255]),
        ([230, 220, 200], DARK, [151, 147, 140]),
        ([200, 40, 30], [0.302748, 0.32, 0.32, 0.0438], [242, 91, 75]),
        ([230, 220, 200], [0.302748, 0.32, 0.32, 0.0438], [214, 206, 189]),
        ([230, 220, 200], [0.985383, -0.32, 0.32, -0.0149], [146, 143, 136]),
    ] {
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &[region([16., 8., 96., 48.], [12.; 4]).with_contrast(rule, PROBED)], Default::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        let surround = backdrop.map(decode);
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
        let bytes = crate::layer_tests::page_bytes(&r, &surface);
        let got = &bytes[((32 * size[0] + 64) * 4) as usize..][..3];
        assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2), "{backdrop:?} under {rule:?}: {got:?}, want {want:?}");
    }
}

#[test]
fn a_fixed_step_keeps_its_direction_where_probes_would_reverse_it() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let light_panel = [0.302748, 0.32, 0.32, -0.1635];
    let body_with = |rule, options, larger: usize| {
        let regions: Vec<_> = std::iter::once(region([16., 8., 96., 48.], [12.; 4]).with_contrast(rule, options))
            .chain((0..larger).map(|i| region([200., 0., 400., 400.], [8.; 4]).with_contrast(LIGHT, [0.6 + 0.01 * i as f32, 1., 0., 0.])))
            .collect();
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &regions, Default::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [1., 1., 1., 1.]).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)[((32 * size[0] + 64) * 4) as usize..][..3].to_vec()
    };
    let body = |options| body_with(light_panel, options, 0);
    assert_eq!(body([0.6, 2., 0., 0.]), [255, 255, 255], "a fixed step away from the text stays at white over white");
    assert_eq!(body([0.6, 2., 0., 0.0823]), [228; 3], "headroom stops the step short of white");
    for larger in [0, BODY_LAYERS] {
        assert_eq!(body_with([0.302748, 0.32, 0.32, 0.], [0.6, 2., 0., 0.0823], larger), [228; 3], "a fixed rule without a step still stops at its cap beside {larger} larger rules");
    }
    let probed = body(PROBED);
    assert!(probed[0] < 230, "probes turn the same step toward the text over white: {probed:?}");
}

#[test]
fn a_chroma_cut_greys_glass_alike_whether_precomputed_or_per_pixel() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let page = |surround: [u8; 3], rule: [f32; 4], options: [f32; 4], larger: usize| {
        let surround = surround.map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
        let regions: Vec<_> = std::iter::once(region([16., 8., 96., 48.], [12.; 4]).with_contrast(rule, options))
            .chain((0..larger).map(|i| region([200., 0., 400., 400.], [8.; 4]).with_contrast(LIGHT, [0.6 + 0.01 * i as f32, 1., 0., 0.])))
            .collect();
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &regions, Default::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let centre = |bytes: Vec<u8>| bytes[((32 * size[0] + 64) * 4) as usize..][..3].to_vec();
    let spread = |rgb: &[u8]| f32::from(rgb.iter().max().unwrap() - rgb.iter().min().unwrap());
    let full = centre(page([230, 180, 60], LIGHT, [0.6, 1., 0., 0.], 0));
    let [precomputed, per_pixel] = [0, BODY_LAYERS].map(|larger| centre(page([230, 180, 60], LIGHT, [0.6, 1., 0.65, 0.], larger)));
    assert!(spread(&precomputed) < 0.5 * spread(&full), "a cut keeps under half the colour: {precomputed:?} from {full:?}");
    assert!(precomputed.iter().zip(&per_pixel).all(|(a, b)| a.abs_diff(*b) <= 2), "precomputed {precomputed:?}, per pixel {per_pixel:?}");
    let [cached_pill, pill] = [0, BODY_LAYERS].map(|larger| centre(page([0, 0, 0], [0.302748, 0.21, 0.32, 0.], [0.6, 1., 0., 0.], larger)));
    assert!(cached_pill.iter().zip(&pill).all(|(a, b)| a.abs_diff(*b) <= 2), "an unstepped pill keeps its gap over black when precomputed: {cached_pill:?}, per pixel {pill:?}");
    for larger in [0, BODY_LAYERS] {
        let cream = page([240, 190, 90], [0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04], larger);
        let interior = (16..48).flat_map(|y| (32..96).map(move |x| ((y * size[0] + x) * 4) as usize));
        assert!(interior.clone().any(|i| cream[i] < 255), "cream on light panel glass flattens against the edge beside {larger} larger rules: {:?}", centre(cream.clone()));
    }
}

#[test]
fn the_largest_unprobed_rules_are_the_ones_computed_at_blur_resolution() {
    let panel = ([0.302748, 0.32, 0.32, -0.1635], [0.6, 2., 0., 0.]);
    let switcher = ([0.985383, -0.32, 0.32, 0.0199], SURROUND_ONLY);
    let pill = (LIGHT, [0.6, 1., 0., 0.]);
    let regions = [
        region([0., 0., 400., 40.], [8.; 4]).with_contrast(pill.0, pill.1),
        region([0., 0., 300., 300.], [8.; 4]).with_contrast([0.302748, 0.32, 0.32, 0.0812], PROBED),
        region([0., 50., 100., 200.], [8.; 4]).with_contrast(panel.0, panel.1),
        region([200., 50., 100., 200.], [8.; 4]).with_contrast(panel.0, panel.1),
        BackdropRegion::rounded([0., 300., 180., 180.], [90.; 4], BackdropRegion::CIRCULAR).with_contrast(switcher.0, switcher.1),
        region([0., 260., 500., 40.], [8.; 4]),
    ];
    assert_eq!(still_rules_by_area(&regions), [[panel.0, panel.1], [switcher.0, switcher.1], [pill.0, pill.1]],
        "unprobed fixed, surround-step and unstepped rules share precomputed bodies; probed glass stays per pixel");
    assert_eq!(still_rules_by_area(&regions[5..]), Vec::<[[f32; 4]; 2]>::new());
}

#[test]
fn a_rule_keeps_its_body_slot_until_it_falls_out_of_the_largest_three() {
    let rect = |r: &BackdropRegion| PixelRect::new(r.bounds[0] as u32, r.bounds[1] as u32, (r.bounds[0] + r.bounds[2]) as u32, (r.bounds[1] + r.bounds[3]) as u32);
    let glass = |x: f32, width: f32, falloff: f32| region([x, 0., width, 100.], [8.; 4]).with_contrast(LIGHT, [falloff, 1., 0., 0.]);
    let mut slots = [None; BODY_LAYERS];
    let mut first = [glass(0., 400., 0.6), glass(500., 300., 0.61), glass(900., 200., 0.62), glass(1200., 100., 0.63)];
    assert_eq!(assign_body_slots(&mut slots, &mut first, true), [true; 3]);
    let mut second = [glass(0., 400., 0.6), glass(500., 300., 0.61), glass(900., 200., 0.62), glass(1200., 250., 0.63)];
    assert_eq!(assign_body_slots(&mut slots, &mut second, true), [false, false, true], "only the slot that changes rule is rebuilt");
    assert_eq!(second.map(|r| r.contrast_options[1]), [4., 5., 1., 6.], "the evicted rule goes per pixel and the newcomer takes its slot");
    let mut repaint = Vec::new();
    repaint_changed_regions(&first.map(|r| (r, rect(&r))), &second.map(|r| (r, rect(&r))), &mut repaint);
    assert!(repaint.contains(&rect(&second[2])) && repaint.contains(&rect(&second[3])), "the glass whose body moved repaints: {repaint:?}");
    assert!(!repaint.contains(&rect(&second[0])) && !repaint.contains(&rect(&second[1])), "glass that kept its slot does not repaint: {repaint:?}");
    let mut third = [glass(0., 260., 0.6), glass(500., 300., 0.61), glass(900., 200., 0.62), glass(1200., 400., 0.63)];
    assert_eq!(assign_body_slots(&mut slots, &mut third, true), [false; 3], "a new order among the same three rebuilds nothing");
    assert_eq!(third.map(|r| r.contrast_options[1]), [4., 5., 1., 6.]);
}

#[test]
fn every_precomputed_body_shows_its_own_rule_with_and_without_chrome() {
    let size = [256, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let surround = [200u8, 40, 30].map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let glass = |slot: usize| region([8. + 80. * slot as f32, 8., 72., 48.], [12.; 4]);
    let bodies: Vec<_> = [LIGHT, [0.302748, 0.5, 0.32, 0.], [0.302748, 0.65, 0.32, 0.]].into_iter().enumerate()
        .map(|(slot, rule)| glass(slot).with_contrast(rule, PROBED)).collect();
    let centre = |slot: usize, regions: &[BackdropRegion], tint: Option<[u8; 4]>| {
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, regions, Default::default(), false);
        if let Some(tint) = tint {
            flat_chrome(&r, &mut presenter, size, FORMAT, tint);
        }
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
        let bytes = crate::layer_tests::page_bytes(&r, &surface);
        bytes[((32 * size[0] + 44 + 80 * slot as u32) * 4) as usize..][..3].to_vec()
    };
    for tint in [None, Some([20, 20, 20, 96])] {
        let plain = centre(0, &[glass(0)], tint);
        for slot in 0..3 {
            let (alone, together) = (centre(slot, &bodies[slot..=slot], tint), centre(slot, &bodies, tint));
            assert!(alone.iter().zip(&plain).any(|(a, p)| a.abs_diff(*p) > 8), "slot {slot}, chrome {tint:?}: the body {alone:?} differs from plain glass {plain:?}");
            assert!(alone.iter().zip(&together).all(|(a, t)| a.abs_diff(*t) <= 1), "slot {slot}, chrome {tint:?}: alone {alone:?}, beside the others {together:?}");
            let [none, half] = [0., 0.5].map(|strength| centre(slot, &bodies.iter().map(|body| body.with_strength(strength)).collect::<Vec<_>>(), tint));
            assert!(half.iter().zip(none.iter().zip(&alone)).all(|(h, (n, a))| h.abs_diff(n.midpoint(*a)) <= 1),
                "slot {slot}, chrome {tint:?}: half-strength glass {half:?} lies midway between none {none:?} and full {alone:?}");
        }
    }
}

#[test]
fn round_glass_draws_its_straight_band_as_an_interior() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    let plain = region([16., 8., 160., 48.], [24.; 4]);
    let contrast = plain.with_contrast(LIGHT, PROBED);
    for pill in [plain, contrast, plain.with_strength(0.5), contrast.with_strength(0.5)] {
        blur.set_regions(&[pill]);
        let mut encoder = r.device().create_command_encoder(&Default::default());
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        blur.encode(&r, &mut encoder, &mut uploads, [256, 128], 0, layer_core::Affine::IDENTITY, [0, 0], false, None, |_, _, _| {}, None, &mut Vec::new()).unwrap();
        uploads.finish_raw(&encoder);
        r.queue().submit([encoder.finish()]);
        let interiors: Vec<_> = blur.interiors().iter().map(|(area, fill)| (*area, fill.strength)).collect();
        assert_eq!(interiors, [(PixelRect::new(41, 10, 151, 54), pill.shape[1])], "{:?}", pill.contrast);
    }
}

#[test]
fn a_body_computed_at_blur_resolution_matches_one_computed_per_pixel() {
    let size = [256, 128];
    let r = document(size);
    let surface = texture(&r, size);
    let panel = region([64., 4., 128., 56.], [12.; 4]).with_contrast([0.302748, 0.32, 0.32, -0.1635], [0.6, 2., 0., 0.]);
    let larger = |falloff| region([0., 68., 256., 56.], [12.; 4]).with_contrast(LIGHT, [falloff, 1., 0., 0.]);
    let row = |regions: &[BackdropRegion]| {
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, regions, Default::default(), false);
        let bytes = present(&r, &mut presenter, &surface, 0.);
        (80..176).map(|x| bytes[((32 * size[0] + x) * 4) as usize]).collect::<Vec<_>>()
    };
    let (precomputed, per_pixel) = (row(&[panel, larger(0.6)]), row(&[panel, larger(0.6), larger(0.61), larger(0.62)]));
    assert_ne!(precomputed.first(), precomputed.last(), "the glass spans the edge of the artwork");
    let worst = precomputed.iter().zip(&per_pixel).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst <= 3, "the precomputed body differs from the per-pixel body by {worst}\n{precomputed:?}\n{per_pixel:?}");
}

#[test]
fn glass_that_changes_rule_while_held_never_shows_the_old_body() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let glass = |rule: [f32; 4]| [region([40., 16., 160., 64.], [12.; 4]).with_contrast(rule, [0.6, 1., 0., 0.])];
    let row = |bytes: Vec<u8>| (60..180).map(|x| bytes[((48 * size[0] + x) * 4) as usize]).collect::<Vec<_>>();
    let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
    fresh.set_backdrop(&r, &glass(DARK), Default::default(), false);
    let expected = row(present(&r, &mut fresh, &surface, 4.));
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &glass(LIGHT), Default::default(), false);
    let light = row(present(&r, &mut presenter, &surface, 0.));
    present(&r, &mut presenter, &surface, 4.);
    presenter.set_backdrop(&r, &glass(DARK), Default::default(), true);
    let held = row(present(&r, &mut presenter, &surface, 4.));
    assert_eq!(presenter.backdrop_frames()[0], 1, "the held frame keeps the moved blur");
    presenter.set_backdrop(&r, &glass(DARK), Default::default(), false);
    let released = row(present(&r, &mut presenter, &surface, 4.));
    let worst = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(worst(&light, &expected) > 40, "the two rules must look different");
    assert!(worst(&held, &expected) <= 3, "held: {held:?}\nexpected: {expected:?}");
    assert!(worst(&released, &expected) <= 3, "released: {released:?}\nexpected: {expected:?}");
}

#[test]
fn glass_shown_again_while_held_never_shows_an_earlier_rule() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let glass = |bounds, rule: [f32; 4]| region(bounds, [12.; 4]).with_contrast(rule, [0.6, 1., 0., 0.]);
    let [a, b] = [[40., 16., 160., 64.], [352., 16., 120., 64.]];
    let row = |bytes: Vec<u8>| (60..180).map(|x| bytes[((48 * size[0] + x) * 4) as usize]).collect::<Vec<_>>();
    let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
    fresh.set_backdrop(&r, &[glass(a, DARK), glass(b, DARK)], Default::default(), false);
    let expected = row(present(&r, &mut fresh, &surface, 4.));
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &[glass(a, LIGHT)], Default::default(), false);
    let light = row(present(&r, &mut presenter, &surface, 0.));
    presenter.set_backdrop(&r, &[glass(b, DARK)], Default::default(), false);
    present(&r, &mut presenter, &surface, 0.);
    present(&r, &mut presenter, &surface, 4.);
    presenter.set_backdrop(&r, &[glass(a, DARK), glass(b, DARK)], Default::default(), true);
    let held = row(present(&r, &mut presenter, &surface, 4.));
    let worst = |x: &[u8], y: &[u8]| x.iter().zip(y).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    assert!(worst(&light, &expected) > 40, "the two rules must look different");
    assert!(worst(&held, &expected) <= 3, "held: {held:?}\nexpected: {expected:?}");
}

#[test]
fn precomputed_bodies_follow_new_glass_and_camera_moves_over_a_reused_blur() {
    let size = [512, 256];
    let r = document(size);
    let surface = texture(&r, size);
    let rule = (LIGHT, [0.6, 1., 0., 0.]);
    let glass = [region([40., 16., 120., 64.], [12.; 4]), region([300., 140., 120., 64.], [12.; 4])].map(|g| g.with_contrast(rule.0, rule.1));
    let larger: Vec<_> = (0..BODY_LAYERS).map(|i| region([600., 0., 400., 400.], [8.; 4]).with_contrast(LIGHT, [0.7 + 0.01 * i as f32, 1., 0., 0.])).collect();
    let rows = |evicted: bool| {
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        let cover = region([0., 0., size[0] as f32, size[1] as f32], [0.; 4]).with_strength(0.);
        let mut rows = Vec::new();
        for (count, zoom) in [(1, 1.), (2, 1.), (2, 1.25)] {
            let regions: Vec<_> = std::iter::once(cover).chain(glass[..count].iter().copied()).chain(larger.iter().filter(|_| evicted).copied()).collect();
            presenter.set_backdrop(&r, &regions, Default::default(), false);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            let camera = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
            presenter.present(&r, &surface.create_view(&Default::default()), camera, [0., 0., 0., 1.]).unwrap();
            let bytes = crate::layer_tests::page_bytes(&r, &surface);
            rows.push((60..140).map(|x| bytes[((48 * size[0] + x) * 4) as usize])
                .chain((320..400).filter(|_| count == 2).map(|x| bytes[((172 * size[0] + x) * 4) as usize])).collect::<Vec<_>>());
        }
        (rows, presenter.backdrop_frames())
    };
    let ((computed, frames), (per_pixel, _)) = (rows(false), rows(true));
    assert_eq!(frames[0], 1, "every later frame reuses the blur: {frames:?}");
    for (frame, (a, b)) in computed.iter().zip(&per_pixel).enumerate() {
        let worst = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 3, "frame {frame}: the precomputed bodies differ from per-pixel ones by {worst}\n{a:?}\n{b:?}");
    }
}

#[test]
fn plain_and_contrast_glass_keep_their_order_when_they_overlap() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let plain = [200u8, 40, 30];
    let surround = plain.map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    for (body, rule) in [("computed at blur resolution", LIGHT), ("computed per pixel", [0.302748, 0.32, 0.32, 0.0812])] {
        for chrome in [false, true] {
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_backdrop(&r, &[
                region([4., 8., 36., 48.], [12.; 4]),
                region([4., 8., 120., 48.], [12.; 4]).with_contrast(rule, PROBED),
                region([88., 8., 36., 48.], [12.; 4]),
            ], Default::default(), false);
            if chrome {
                flat_chrome(&r, &mut presenter, size, FORMAT, [0; 4]);
            }
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
            let bytes = crate::layer_tests::page_bytes(&r, &surface);
            let shows_plain = |x: u32, y: u32| bytes[((y * size[0] + x) * 4) as usize..][..3].iter().zip(plain).all(|(g, w)| g.abs_diff(w) <= 2);
            for (name, (x, y), on_top) in [
                ("contrast over the left plain edge", (22, 9), false),
                ("contrast over the left plain interior", (22, 32), false),
                ("right plain edge over the contrast", (106, 9), true),
                ("right plain interior over the contrast", (106, 32), true),
            ] {
                assert_eq!(shows_plain(x, y), on_top, "{name}, body {body}, chrome {chrome}");
            }
        }
    }
}

#[test]
fn concave_corners_keep_their_sign_when_radii_are_fitted() {
    assert_eq!(BackdropRegion::rounded([0., 30., 98., 6.], [0., -6., 0., 0.], BackdropRegion::SQUIRCLE).radii, [0., -6., 0., 0.]);
    assert_eq!(BackdropRegion::rounded([0., 0., 20., 6.], [-12., -12., 0., 0.], BackdropRegion::SQUIRCLE).radii, [-6., -6., 0., 0.]);
}

#[test]
fn contrast_glass_and_its_fallback_keep_their_color_on_every_float_output() {
    use crate::SdrSurfaceColor::*;
    let size = [64, 32];
    let raster = document(size);
    let format = wgpu::TextureFormat::Rgba16Float;
    let (target, view_target) = crate::create_target(raster.device(), size, format, "contrast glass output");
    for (color, body, fallback) in [(ExtendedLinearSrgb, 0.2415, 0.2140), (WindowsScrgb, 0.6128, 0.5431),
        (Bt2100Pq, 0.4384, 0.4270), (ExtendedSrgb, 0.5286, 0.5), (DisplayP3, 0.5286, 0.5)] {
        let mut presenter = ViewportPresenter::for_surface(&raster, format, color).unwrap();
        presenter.set_backdrop(&raster, &[region([8., 4., 48., 24.], [8.; 4]).with_contrast(LIGHT, PROBED)], Default::default(), false);
        pollster::block_on(presenter.prepare(&raster)).unwrap();
        presenter.present(&raster, &view_target, view(size, -4096.), [0., 0., 0., 1.]).unwrap();
        let glass = crate::test_support::float_pixels(&raster, &target)[16 * 64 + 32];
        assert!(glass[..3].iter().all(|v| (v - body).abs() < 0.003), "{color:?}: glass {glass:?}, want {body}");
        let mut encoder = raster.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&raster, &mut encoder, &view_target, view(size, 0.), false,
            &[(region([8., 4., 48., 24.], [8.; 4]), [0.5, 0.5, 0.5, 1.])]).unwrap();
        raster.queue().submit([encoder.finish()]);
        let held = crate::test_support::float_pixels(&raster, &target)[16 * 64 + 32];
        assert!(held[..3].iter().all(|v| (v - fallback).abs() < 0.003), "{color:?}: fallback {held:?}, want {fallback}");
    }
}

#[test]
fn a_change_under_stepped_glass_repaints_the_whole_glass() {
    let rect = |x, y, w, h| PixelRect::new(x, y, x + w, y + h);
    let plain = region([0., 0., 100., 40.], [8.; 4]);
    let stepped = region([0., 50., 100., 40.], [8.; 4]).with_contrast([0.302748, 0.32, 0.32, 0.0438], PROBED);
    let resting = region([0., 100., 100., 40.], [8.; 4]).with_contrast(LIGHT, PROBED);
    let drawn = [(plain, rect(0, 0, 100, 40)), (stepped, rect(0, 50, 100, 40)), (resting, rect(0, 100, 100, 40))];
    let per_region: Vec<_> = drawn.iter().map(|(_, b)| *b).collect();
    for (cached, want) in [
        (per_region, vec![rect(80, 0, 20, 40), rect(80, 50, 20, 40), rect(80, 100, 20, 40), rect(0, 50, 100, 40)]),
        (vec![rect(0, 0, 200, 200)], vec![rect(80, 0, 40, 140), rect(0, 50, 100, 40)]),
    ] {
        let mut repaint = Vec::new();
        repaint_changed_glass(&drawn, [200, 200], &cached, &[rect(80, 0, 40, 140)], &mut repaint);
        assert_eq!(repaint, want, "a step chosen over the whole glass changes everywhere when any of its backdrop changes");
    }
}

#[test]
fn reordering_overlapping_glass_repaints_both() {
    let rect = |x, y, w, h| PixelRect::new(x, y, x + w, y + h);
    let pill = (region([0., 0., 100., 40.], [8.; 4]).with_contrast(LIGHT, PROBED), rect(0, 0, 100, 40));
    let well = (region([10., 5., 60., 30.], [8.; 4]).with_contrast([0.302748, 0.32, 0.32, -0.0611], PROBED), rect(10, 5, 60, 30));
    let other = (region([0., 60., 100., 40.], [8.; 4]), rect(0, 60, 100, 40));
    let mut repaint = Vec::new();
    repaint_changed_regions(&[pill, well, other], &[well, pill, other], &mut repaint);
    assert_eq!(repaint, [rect(10, 5, 60, 30)], "the glass now on top shows where the two overlap");
    let mut repaint = Vec::new();
    repaint_changed_regions(&[pill, well, pill], &[pill, pill, well], &mut repaint);
    assert_eq!(repaint, [rect(10, 5, 60, 30)], "a well raised above one of two identical pills shows where they overlap");
}

#[test]
fn removing_the_last_contrast_glass_shows_the_artwork_under_it_again() {
    let size = [128, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let bare = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[region([8., 8., 96., 48.], [12.; 4]).with_contrast(DARK, PROBED)], Default::default(), false);
    let glass = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[], Default::default(), false);
    let removed = present(&r, &mut presenter, &surface, 0.);
    assert_ne!(glass, bare);
    assert_eq!(removed, bare, "the artwork returns under the former glass");
}

#[test]
fn ui_alone_frames_draw_still_glass_fallbacks_on_rotated_surfaces() {
    let size = [64, 32];
    let r = document(size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.prepare_chrome(&r);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    let orange = [0.8, 0.4, 0.2, 1.];
    let fallback = [(region([8., 8., 24., 16.], [4.; 4]), orange), (region([52., 0., 12., 12.], [0., -6., 0., 0.]), orange)];
    for turns in 0..4 {
        let buffer = if turns % 2 == 1 { [size[1], size[0]] } else { size };
        let surface = texture(&r, buffer);
        presenter.set_surface_rotation(turns);
        let mut encoder = r.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&r, &mut encoder, &surface.create_view(&Default::default()), view(size, 0.), false, &fallback).unwrap();
        r.queue().submit([encoder.finish()]);
        let bytes = crate::layer_tests::page_bytes(&r, &surface);
        let at = |[x, y]: [f32; 2]| {
            let [x, y] = region([x, y, 0., 0.], [0.; 4]).rotated(turns, size.map(|v| v as f32)).bounds.map(|v| v as u32)[..2].try_into().unwrap();
            bytes[((y * buffer[0] + x) * 4) as usize..][..3].to_vec()
        };
        let [lit, bare] = [vec![204, 102, 51], vec![0, 0, 0]];
        assert_eq!([at([20., 16.]), at([48., 16.]), at([54., 9.]), at([62., 1.])], [lit.clone(), bare.clone(), lit, bare],
            "turn {turns}: the concave foot corner stays cut");
    }
}

#[test]
fn glass_over_a_still_matches_the_canvas_that_replaces_it() {
    let size = [256, 128];
    let r = document(size);
    let (surface, still) = (texture(&r, size), texture(&r, size));
    present(&r, &mut ViewportPresenter::for_renderer(&r, FORMAT), &still, 0.);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let (base, window) = ([32., 24., 112., 80.], [96., 40., 128., 64.]);
    presenter.set_backdrop(&r, &[region(base, [12.; 4]).with_contrast(DARK, PROBED)], Default::default(), false);
    presenter.set_elevated_backdrop(&r, &[vec![region(window, [12.; 4])]], Default::default(), false);
    let canvas = present(&r, &mut presenter, &surface, 0.);
    presenter.set_still(&r, Some((&still, [0., 0., 128., 128.])));
    let ui_alone = |presenter: &mut ViewportPresenter| {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&r, &mut encoder, &surface.create_view(&Default::default()), view(size, 0.), false, &[]).unwrap();
        r.submit_commands([encoder.finish()]);
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let over_still = ui_alone(&mut presenter);
    for [x, y] in [[40u32, 60], [80, 34], [80, 90], [110, 64], [128, 64], [150, 50], [210, 64]] {
        let at = |bytes: &[u8]| -> [u8; 4] { bytes[((y * size[0] + x) * 4) as usize..][..4].try_into().unwrap() };
        assert!(at(&over_still).iter().zip(at(&canvas)).all(|(a, b)| a.abs_diff(b) <= 2), "{x},{y}: {:?} over the still, {:?} over the canvas", at(&over_still), at(&canvas));
    }
    present(&r, &mut ViewportPresenter::for_renderer(&r, FORMAT), &still, 64.);
    assert_eq!(ui_alone(&mut presenter), over_still, "one still is blurred once");
    presenter.set_still(&r, None);
    assert_eq!(present(&r, &mut presenter, &surface, 0.), canvas, "nothing of the still stays under the canvas");
}

#[test]
fn held_artwork_damage_refreshes_the_glass_on_release() {
    let size = [256, 128];
    let glass = [region([140., 32., 96., 64.], [12.; 4])];
    let mut r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_target_retention(crate::TargetRetention::Kept);
    presenter.set_backdrop(&r, &glass, Default::default(), false);
    let before = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &glass, Default::default(), true);
    paint_near_glass(&mut r, size);
    let held = present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [1, 1]);
    let at = |bytes: &[u8]| bytes[((64 * 256 + 144) * 4) as usize];
    assert_eq!(at(&held), at(&before));
    presenter.set_backdrop(&r, &glass, Default::default(), false);
    assert!(presenter.needs_present(&r, view(size, 0.), [0., 0., 0., 1.]));
    let released = present(&r, &mut presenter, &surface, 0.);
    assert_eq!(presenter.backdrop_frames(), [2, 1]);
    assert!(at(&released) < at(&held));
}

#[test]
fn regions_follow_the_surface_rotation() {
    let logical = region([10., 5., 20., 10.], [1., 2., 3., 4.]);
    let size = [100., 50.];
    assert_eq!(logical.rotated(0, size), logical);
    assert_eq!(logical.rotated(1, size), region([35., 10., 10., 20.], [4., 1., 2., 3.]));
    assert_eq!(logical.rotated(2, size), region([70., 35., 20., 10.], [3., 4., 1., 2.]));
    assert_eq!(logical.rotated(3, size), region([5., 70., 10., 20.], [2., 3., 4., 1.]));
}

fn measure(r: &WgpuRasterizer, iterations: u32, mut encode: impl FnMut(&mut wgpu::CommandEncoder, u32)) -> Vec<f64> {
    let queries = r.device().create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("backdrop timing"),
        ty: wgpu::QueryType::Timestamp,
        count: 2 * iterations,
    });
    let resolve = r.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16 * iterations as u64,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = r.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16 * iterations as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let marker = texture(r, [1, 1]).create_view(&Default::default());
    let stamp = |encoder: &mut wgpu::CommandEncoder, index: u32, begin: bool| {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &marker,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                query_set: &queries,
                beginning_of_pass_write_index: begin.then_some(index),
                end_of_pass_write_index: (!begin).then_some(index),
            }),
            occlusion_query_set: None,
            multiview_mask: None,
        });
    };
    for i in 0..iterations {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        stamp(&mut encoder, 2 * i, true);
        encode(&mut encoder, i);
        stamp(&mut encoder, 2 * i + 1, false);
        r.queue().submit([encoder.finish()]);
    }
    let mut encoder = r.device().create_command_encoder(&Default::default());
    encoder.resolve_query_set(&queries, 0..2 * iterations, &resolve, 0);
    encoder.copy_buffer_to_buffer(&resolve, 0, &readback, 0, 16 * iterations as u64);
    r.queue().submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    r.device().poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
    let period = r.queue().get_timestamp_period() as f64;
    let data = readback.slice(..).get_mapped_range().unwrap();
    let stamps: Vec<u64> = data.as_chunks::<8>().0.iter().map(|c| u64::from_ne_bytes(*c)).collect();
    let mut ms: Vec<f64> = stamps.as_chunks::<2>().0.iter().skip((iterations as usize / 10).min(10)).map(|p| (p[1] - p[0]) as f64 * period / 1e6).collect();
    ms.sort_by(f64::total_cmp);
    ms
}

fn layout(scale: f32, extent: [u32; 2]) -> Vec<BackdropRegion> {
    let [sx, sy] = [extent[0] as f32 / scale / 1600., extent[1] as f32 / scale / 1000.];
    [
        [1510., 7., 36., 34., 9.72], [6., 7., 36., 34., 9.72], [1564., 12., 24., 24., 12.],
        [48., 7., 448., 34., 9.18], [710., 6., 180., 36., 9.72], [1360., 6., 144., 36., 9.72],
        [1243., 970., 87., 24., 6.48], [6., 48., 36., 946., 9.72], [48., 48., 242., 432., 9.72],
        [48., 485.6, 242., 180., 9.72], [48., 671.5, 242., 323., 9.72], [1340., 48., 254., 232., 9.72],
        [1340., 286.3, 254., 279., 9.72], [1340., 571., 254., 423., 9.72], [296., 48., 1038., 36., 9.72],
    ]
    .map(|[x, y, w, h, r]| {
        let right = x > 800.;
        let bottom = y > 500.;
        let x = if right { x + 1600. * (sx - 1.) } else { x };
        let y = if bottom { y + 1000. * (sy - 1.) } else { y };
        let h = if h > 400. { h + 1000. * (sy - 1.) } else { h };
        let w = if w > 1000. { w + 1600. * (sx - 1.) } else { w };
        region([x * scale, y * scale, w * scale, h * scale], [r / 0.54 * scale; 4])
    })
    .to_vec()
}

#[test]
#[ignore = "hardware GPU timing: cargo test --release -p layer-render-wgpu backdrop_blur_cost -- --ignored --nocapture"]
fn backdrop_blur_cost() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    eprintln!("adapter: {:?}", r.adapter().get_info());
    let iterations = std::env::var("LAYER_BLUR_BENCH_ITERATIONS").map_or(200, |v| v.parse().unwrap());
    for (scale, extent) in [(1., [1600, 1000]), (2., [3200, 2000]), (1., [3840, 2160]), (2., [5120, 2880])] {
        let camera = |x: f32| ViewState {
            width_px: extent[0],
            height_px: extent[1],
            document_to_surface: [0.8, 0.1, -0.1, 0.8, x, 100.],
            };
        let mut artwork=Artwork::new([4096,3072]).unwrap();
        crate::test_support::add_paint(&mut artwork,"bench",[4096,3072]);
        let index=Arc::new(SceneIndex::build(&artwork).unwrap());
        crate::test_support::submit_ready(&mut r, FramePacket {
            view: camera(200.),
            reset_layers: true,
            ..packet(SceneView::new(&artwork,&index),[4096,3072])
        })
        .unwrap();
        let target = texture(&r, extent).create_view(&Default::default());
        let surround = [0.2, 0.2, 0.2, 1.];
        let median = |v: &[f64]| v[v.len() / 2];
        let p95 = |v: &[f64]| v[v.len() * 95 / 100];
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        let present = measure(&r, iterations, |encoder, i| {
            presenter.encode(&r, encoder, &target, camera(200. + (i % 2) as f32), surround).unwrap();
            presenter.commit_present(true);
        });
        let regions = layout(scale, extent);
        let area: f32 = regions.iter().map(|r| r.bounds[2] * r.bounds[3]).sum();
        for style in [BackdropBlurStyle { levels: 3, offset: 2.9 }, BackdropBlurStyle { levels: 3, offset: 3.4 }, BackdropBlurStyle { levels: 4, offset: 2.5 }] {
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_backdrop(&r, &regions, style, false);
            let mut cpu = Vec::new();
            let moving = measure(&r, iterations, |encoder, i| {
                let start = std::time::Instant::now();
                presenter.encode(&r, encoder, &target, camera(200. + 400. * (i % 2) as f32), surround).unwrap();
                presenter.commit_present(true);
                cpu.push(start.elapsed().as_secs_f64() * 1000.);
            });
            cpu.sort_by(f64::total_cmp);
            let moved = measure(&r, iterations, |encoder, i| {
                presenter.encode(&r, encoder, &target, camera(200. + i as f32), surround).unwrap();
                presenter.commit_present(true);
            });
            let cached = measure(&r, iterations, |encoder, _| {
                presenter.encode(&r, encoder, &target, camera(200.), surround).unwrap();
                presenter.commit_present(true);
            });
            let bar = region([extent[0] as f32 * 0.4, extent[1] as f32 * 0.8, 360. * scale, 44. * scale], [14. * scale; 4]);
            let with_bar: Vec<_> = regions.iter().copied().chain([bar]).collect();
            let mut retained = ViewportPresenter::for_renderer(&r, FORMAT);
            retained.set_target_retention(crate::TargetRetention::Kept);
            retained.set_backdrop(&r, &regions, style, false);
            let toggled = measure(&r, iterations, |encoder, i| {
                retained.set_backdrop(&r, if i % 2 == 0 { &with_bar } else { &regions }, style, false);
                retained.encode(&r, encoder, &target, camera(200.), surround).unwrap();
                retained.commit_present(true);
            });
            eprintln!(
                "{extent:?} @{scale}x glass {:.0}% of surface, reach {}px, levels {} offset {}: viewport median {:.4} ms p95 {:.4}; with glass, recomputing camera median {:.4} ms p95 {:.4} (CPU encode {:.4} ms), moved blur median {:.4} ms, cached median {:.4} ms p95 {:.4}, retained bar shown or hidden median {:.4} ms p95 {:.4}",
                100. * area / (extent[0] * extent[1]) as f32,
                style.reach(),
                style.levels,
                style.offset,
                median(&present),
                p95(&present),
                median(&moving),
                p95(&moving),
                median(&cpu),
                median(&moved),
                median(&cached),
                p95(&cached),
                median(&toggled),
                p95(&toggled),
            );
        }
    }
}

#[test]
fn glass_at_fit_filters_repeating_stripes_without_allocating_next_mip() {
    let extent = [2048, 2048];
    let mut artwork = Artwork::new(extent).unwrap();
    let (layer, _) = crate::test_support::add_paint(&mut artwork, "Stripes", extent);
    let stripes = layer_core::color::source::rgba8_source(extent, |x, _| {
        if (x % 8) >= 2 && (x % 8) < 6 { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
    });
    let OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else { unreachable!() };
    artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(stripes.into()));
    let doc = layer_core::Document::from_artwork(artwork).unwrap();

    let fit = ViewState { width_px: 1024, height_px: 1024, document_to_surface: [0.5, 0., 0., 0.5, 0., 0.] };
    let blend = ViewState { width_px: 600, height_px: 600, document_to_surface: [0.27, 0., 0., 0.27, 0., 0.] };

    let mut skipped = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut skipped, FramePacket { view: fit, reset_layers: true, ..packet(doc.scene(), extent) });
    let cache = skipped.scale_display.as_ref().unwrap();
    assert_eq!(cache.plan.level, 1);
    assert!(cache.pixels.next().is_none(), "Fit view keeps next-mip skip active");

    let mut with_mip = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut with_mip, FramePacket { view: blend, reset_layers: true, ..packet(doc.scene(), extent) });
    let mip_cache = with_mip.scale_display.as_ref().unwrap();
    assert_eq!(mip_cache.plan.level, 1);
    assert!(mip_cache.pixels.committed_next().is_some(), "reference has real level-2 mip");

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let panel = [region([256., 256., 512., 512.], [16.; 4])];
    let present_glass = |r: &WgpuRasterizer| {
        let (tex, surface) = crate::create_target(r.device(), [1024, 1024], format, "fit glass stripe test");
        let mut presenter = ViewportPresenter::for_surface(r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        presenter.set_backdrop(r, &panel, Default::default(), false);
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &surface, fit, [0., 0., 0., 1.]).unwrap();
        crate::layer_tests::page_bytes(r, &tex)
    };
    let actual = present_glass(&skipped);
    let expected = present_glass(&with_mip);
    assert!(skipped.scale_display.as_ref().unwrap().pixels.next().is_none());

    let (mut max_diff, mut sum, mut count) = (0u8, 0u64, 0u64);
    for y in 384..640 {
        for x in 384..640 {
            let i = ((y * 1024 + x) * 4) as usize;
            for c in 0..3 {
                max_diff = max_diff.max(actual[i + c].abs_diff(expected[i + c]));
            }
            sum += u64::from(actual[i]);
            count += 1;
        }
    }
    let mean = sum as f64 / count as f64;
    assert!(max_diff <= 2, "Fit glass without next mip must match real level-2 mip: max_diff={max_diff}, mean={mean:.1}");
    assert!((180.0..=196.0).contains(&mean), "glass over 0,1,1,0 stripes must average near sRGB 188 (linear 0.5), got {mean:.1}");
}

fn flat_chrome(r: &WgpuRasterizer, presenter: &mut ViewportPresenter, extent: [u32; 2], format: wgpu::TextureFormat, tint: [u8; 4]) {
    let chrome = r.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("test chrome overlay"),
        size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let pixels: Vec<u8> = std::iter::repeat_n(tint, (extent[0] * extent[1]) as usize).flatten().collect();
    r.queue().write_texture(
        chrome.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(extent[0] * 4), rows_per_image: None },
        wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
    );
    let [red, green, blue, alpha] = tint.map(|c| c as f32 / 255.);
    let shader = r.device().create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("flat overlay"),
        source: wgpu::ShaderSource::Wgsl(format!(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{ let c = array(vec2(-1.,-1.), vec2(3.,-1.), vec2(-1.,3.)); return vec4(c[i], 0., 1.); }}\n\
             @fragment fn fs() -> @location(0) vec4<f32> {{ return vec4({red:?}, {green:?}, {blue:?}, {alpha:?}); }}"
        ).into()),
    });
    let layout = r.device().create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
    let group = r.device().create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
    let pipeline_layout = r.device().create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
    let pipeline = r.device().create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("flat overlay"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    presenter.prepare_chrome(r);
    presenter.overlay(Some((pipeline, group, chrome, vec![[0, 0, extent[0], extent[1]]])), [[0, 0, extent[0], extent[1]]]);
}

#[test]
fn fused_chrome_glass_interiors_dither_shallow_gradients_on_eight_bit_targets() {
    let extent = [512, 128];
    let mut artwork = Artwork::new(extent).unwrap();
    let (layer, _) = crate::test_support::add_paint(&mut artwork, "Gradient", extent);
    let ramp = layer_core::color::source::rgba8_source(extent, |x, _| {
        let v = (40 + (x * 80) / extent[0]) as u8;
        [v, v, v, 255]
    });
    let OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else { unreachable!() };
    artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(ramp.into()));
    let index = Arc::new(SceneIndex::build(&artwork).unwrap());
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket {
        view: view(extent, 0.),
        reset_layers: true,
        ..packet(SceneView::new(&artwork, &index), extent)
    });

    for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb] {
        let (target, target_view) = crate::create_target(r.device(), extent, format, "fused glass test");
        let mut presenter = ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        presenter.set_backdrop(&r, &[region([0., 0., extent[0] as f32, extent[1] as f32], [12.; 4])], Default::default(), false);
        flat_chrome(&r, &mut presenter, extent, format, [34, 34, 34, 215]);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target_view, view(extent, 0.), [0., 0., 0., 1.]).unwrap();
        let bytes = crate::layer_tests::page_bytes(&r, &target);

        let mut max_run = 0u32;
        for y in 24..extent[1] - 24 {
            let mut run = 1u32;
            let mut prev = bytes[((y * extent[0] + 48) * 4) as usize];
            for x in 49..extent[0] - 48 {
                let cur = bytes[((y * extent[0] + x) * 4) as usize];
                if cur == prev {
                    run += 1;
                } else {
                    max_run = max_run.max(run);
                    prev = cur;
                    run = 1;
                }
            }
            max_run = max_run.max(run);
        }
        assert!(max_run < 16, "{format:?}: fused glass interior still shows wide posterization bands: max_run={max_run}");
    }
}

#[test]
fn fused_glass_keeps_flat_backdrops_within_one_code_and_black_and_white_exact() {
    let codes = [0u8, 1, 3, 12, 64, 128, 200, 250, 254, 255];
    let stripe = 160u32;
    let extent = [stripe * codes.len() as u32, 96];
    let doc_extent = [extent[0], extent[1] + 128];
    let flat_view = ViewState { width_px: extent[0], height_px: extent[1], document_to_surface: [1., 0., 0., 1., 0., -64.] };
    let mut artwork = Artwork::new(doc_extent).unwrap();
    let (layer, _) = crate::test_support::add_paint(&mut artwork, "Stripes", doc_extent);
    let stripes = layer_core::color::source::rgba8_source(doc_extent, |x, _| {
        let v = codes[(x / stripe) as usize];
        [v, v, v, 255]
    });
    let OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else { unreachable!() };
    artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(stripes.into()));
    let index = Arc::new(SceneIndex::build(&artwork).unwrap());
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket {
        view: flat_view,
        reset_layers: true,
        ..packet(SceneView::new(&artwork, &index), doc_extent)
    });
    let decode = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let encode = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
    let tint = [8u8, 64, 128, 160];
    let alpha = tint[3] as f32 / 255.;

    for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb] {
        let glass = |chrome: [u8; 4]| {
            let (target, target_view) = crate::create_target(r.device(), extent, format, "flat glass test");
            let mut presenter = ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
            presenter.set_backdrop(&r, &[region([0., 0., extent[0] as f32, extent[1] as f32], [12.; 4])], Default::default(), false);
            flat_chrome(&r, &mut presenter, extent, format, chrome);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &target_view, flat_view, [0., 0., 0., 1.]).unwrap();
            crate::layer_tests::page_bytes(&r, &target)
        };
        let block = |i: usize| {
            let left = i as u32 * stripe + 60;
            (left..left + 40).flat_map(|x| (24..72).map(move |y| (x, y))).map(move |(x, y)| ((y * extent[0] + x) * 4) as usize)
        };
        let bytes = glass([0, 0, 0, 0]);
        for (i, code) in codes.iter().enumerate() {
            for value in block(i).flat_map(|at| &bytes[at..at + 3]) {
                let allowed = if matches!(code, 0 | 255) { 0 } else { 1 };
                assert!(value.abs_diff(*code) <= allowed, "{format:?}: code {code} shows {value}");
            }
        }
        let bytes = glass(tint);
        for channel in 0..3 {
            let straight = tint[channel] as f32 / tint[3] as f32;
            let expected = 255. * if format.is_srgb() { encode(decode(straight) * alpha) } else { straight * alpha };
            let values: Vec<f32> = block(0).map(|at| bytes[at + channel] as f32).collect();
            let mean = values.iter().sum::<f32>() / values.len() as f32;
            assert!((mean - expected).abs() < 0.5, "{format:?}: translucent chrome channel {channel} averages {mean}, expected {expected}");
            assert!(values.iter().all(|v| (v - expected).abs() < 2.), "{format:?}: translucent chrome channel {channel} strays from {expected}");
        }
    }
}

#[test]
fn contrast_triangle_region_matches_contrast_rounded_region() {
    let size = [128, 64];
    let r = document(size);
    let orange = [235u8, 140, 26];
    let surround = orange.map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let light = ([0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04]);
    let dark = ([0.985383, 0.32, 0.550084, 0.054207], [0.6, 2., 0.65, 0.315299]);
    let rounded = region([8., 8., 48., 48.], [8.; 4]);
    let tri_a = BackdropRegion::triangle([72., 8., 120., 8., 120., 56.], 3);
    let tri_b = BackdropRegion::triangle([72., 8., 120., 56., 72., 56.], 6);

    for turns in [0u32, 1] {
        let buffer = if turns % 2 == 1 { [size[1], size[0]] } else { size };
        let surface = texture(&r, buffer);
        let at = |bytes: &[u8], [x, y]: [f32; 2]| {
            let [rx, ry] = region([x, y, 0., 0.], [0.; 4]).rotated(turns, size.map(|v| v as f32)).bounds.map(|v| v as u32)[..2] else { unreachable!() };
            bytes[((ry * buffer[0] + rx) * 4) as usize..][..3].to_vec()
        };
        for (name, (rule, opts)) in [("light", light), ("dark", dark)] {
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_surface_rotation(turns);
            presenter.set_backdrop(
                &r,
                &[
                    rounded.with_contrast(rule, opts),
                    tri_a.with_contrast(rule, opts),
                    tri_b.with_contrast(rule, opts),
                ],
                Default::default(),
                false,
            );
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
            let bytes = crate::layer_tests::page_bytes(&r, &surface);
            let rect_px = at(&bytes, [32., 32.]);
            let tri_px = at(&bytes, [96., 32.]);
            assert!(tri_px.iter().zip(orange).any(|(a, b)| a.abs_diff(b) > 10), "{name} turn={turns}: triangle contrast had no effect: {tri_px:?}");
            assert!(tri_px.iter().zip(&rect_px).all(|(a, b)| a.abs_diff(*b) <= 1), "{name} turn={turns}: triangle {tri_px:?} diverged from rounded {rect_px:?}");
        }

        let mut warm = ViewportPresenter::for_renderer(&r, FORMAT);
        warm.set_surface_rotation(turns);
        warm.set_backdrop(
            &r,
            &[
                tri_a.with_strength(0.).with_contrast(light.0, light.1),
                tri_b.with_strength(0.).with_contrast(light.0, light.1),
            ],
            Default::default(),
            false,
        );
        pollster::block_on(warm.prepare(&r)).unwrap();
        warm.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [surround[0], surround[1], surround[2], 1.]).unwrap();
        let bytes = crate::layer_tests::page_bytes(&r, &surface);
        let warm_px = at(&bytes, [96., 32.]);
        assert!(warm_px.iter().zip(orange).all(|(a, b)| a.abs_diff(b) <= 1), "turn={turns}: zero-strength triangle drew over surround: {warm_px:?}");

        let mut held = ViewportPresenter::for_renderer(&r, FORMAT);
        held.prepare_chrome(&r);
        pollster::block_on(held.prepare(&r)).unwrap();
        held.set_surface_rotation(turns);
        let tint = [0.8, 0.4, 0.2, 1.];
        let tri = BackdropRegion::triangle([72., 8., 120., 8., 120., 56.], 7);
        let mut encoder = r.device().create_command_encoder(&Default::default());
        held.encode_ui(&r, &mut encoder, &surface.create_view(&Default::default()), view(size, 0.), false, &[(tri, tint)]).unwrap();
        r.queue().submit([encoder.finish()]);
        let held_bytes = crate::layer_tests::page_bytes(&r, &surface);
        assert_eq!(at(&held_bytes, [108., 20.]), vec![204, 102, 51], "turn={turns}: held fallback triangle interior must be tinted");
        assert_eq!(at(&held_bytes, [80., 44.]), vec![0, 0, 0], "turn={turns}: held fallback triangle must clip outside hypotenuse");
    }
}

fn solid_paper_doc(paper: [f32; 4]) -> WgpuRasterizer {
    let mut r = document([512, 256]);
    let mut dab = crate::layer_tests::dab(paper);
    dab.center = layer_core::Point { x: 128., y: 128. };
    dab.radii = [512.; 2];
    let scene = r.artwork_frame.as_ref().unwrap().scene.clone();
    let target = scene.view().targets().find(|t| matches!(t, SourceTarget::Paint(_))).unwrap();
    let mut batch = crate::layer_tests::batch(target);
    batch.damage = layer_core::Rect { min: layer_core::Point { x: 0., y: 0. }, max: layer_core::Point { x: 256., y: 256. } };
    crate::test_support::submit_ready(&mut r, FramePacket {
        view: view([256, 256], 0.),
        dabs: &[dab],
        dab_batches: &[batch],
        composite_all: true,
        ..packet(scene.view(), [256, 256])
    }).unwrap();
    r
}

fn sample_rgb_box(bytes: &[u8], width: u32, [x0, y0, w, h]: [u32; 4]) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    let n = (w * h) as f32;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let i = ((y * width + x) * 4) as usize;
            sum[0] += bytes[i] as f32;
            sum[1] += bytes[i + 1] as f32;
            sum[2] += bytes[i + 2] as f32;
        }
    }
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

fn max_rgb_delta(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
}

#[test]
fn glass_stays_continuous_when_paper_edge_crosses_window_edges_in_1px_steps() {
    let size = [256, 256];
    let r_blue = solid_paper_doc([35. / 255., 95. / 255., 195. / 255., 1.]);
    let r_white = solid_paper_doc([1., 1., 1., 1.]);
    let light_switcher = ([0.302748, 0.32, 0.32, -0.0812], SURROUND_ONLY);
    let dark_switcher = ([0.985383, -0.32, 0.32, -0.0199], SURROUND_ONLY);
    let light_surround = [184u8, 184, 184].map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let dark_surround = [51u8, 51, 51].map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let sample_box = |bytes: &[u8], rect: [u32; 4]| sample_rgb_box(bytes, size[0], rect);
    let max_delta = max_rgb_delta;
    let rotate_box = |[x0, y0, w, h]: [u32; 4], turns: u32| -> [u32; 4] {
        match turns % 4 {
            1 => [size[1] - y0 - h, x0, h, w],
            2 => [size[0] - x0 - w, size[1] - y0 - h, w, h],
            3 => [y0, size[0] - x0 - w, h, w],
            _ => [x0, y0, w, h],
        }
    };

    let mut failures = Vec::new();
    type EdgeCase = (&'static str, [f32; 4], [u32; 4], fn(i32) -> [f32; 2]);
    let edges: &[EdgeCase] = &[
        ("top", [48., 8., 160., 32.], [64, 10, 128, 4], |s| [0., s as f32]),
        ("left", [8., 48., 32., 160.], [10, 64, 4, 128], |s| [s as f32, 0.]),
        ("right", [216., 48., 32., 160.], [242, 64, 4, 128], |s| [-(s as f32), 0.]),
        ("bottom", [48., 216., 160., 32.], [64, 242, 128, 4], |s| [0., -(s as f32)]),
    ];
    for &(edge_name, glass_rect, probe_box, offset_for) in edges {
        let surface = texture(&r_blue, size);
        for (label, contrast, surround) in [
            ("plain-dark", None, [dark_surround[0], dark_surround[1], dark_surround[2], 1.]),
            ("light-sw", Some(light_switcher), [light_surround[0], light_surround[1], light_surround[2], 1.]),
            ("dark-sw", Some(dark_switcher), [dark_surround[0], dark_surround[1], dark_surround[2], 1.]),
        ] {
            let base = region(glass_rect, [12.; 4]);
            let glass = [match contrast {
                Some((rule, opts)) => base.with_contrast(rule, opts),
                None => base,
            }];
            for continuous in [false, true] {
                if edge_name != "top" && !continuous {
                    continue;
                }
                let mut presenter = ViewportPresenter::for_renderer(&r_blue, FORMAT);
                presenter.set_backdrop(&r_blue, &glass, Default::default(), false);
                let mut samples = Vec::new();
                for step in -8i32..=44 {
                    let [tx, ty] = offset_for(step);
                    let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., tx, ty] };
                    if !continuous {
                        presenter = ViewportPresenter::for_renderer(&r_blue, FORMAT);
                        presenter.set_backdrop(&r_blue, &glass, Default::default(), false);
                    }
                    pollster::block_on(presenter.prepare(&r_blue)).unwrap();
                    presenter.present(&r_blue, &surface.create_view(&Default::default()), v, surround).unwrap();
                    let bytes = crate::layer_tests::page_bytes(&r_blue, &surface);
                    samples.push((step, sample_box(&bytes, probe_box)));
                }
                let span = max_delta(samples.first().unwrap().1, samples.last().unwrap().1);
                let mut worst = (0.0f32, 0i32, 0i32);
                let mut worst_edge = (0.0f32, 0i32, 0i32);
                for w in samples.windows(2) {
                    let d = max_delta(w[1].1, w[0].1);
                    if d > worst.0 { worst = (d, w[0].0, w[1].0); }
                    if w[0].0 <= 8 && d > worst_edge.0 { worst_edge = (d, w[0].0, w[1].0); }
                }
                if span < 40.0 || worst.0 > 13.0 || worst_edge.0 > 6.0 {
                    failures.push(format!("{edge_name} {label} cont={continuous}: span={span:.1} worst={:.1}({}->{}) edge={:.1}({}->{})",
                        worst.0, worst.1, worst.2, worst_edge.0, worst_edge.1, worst_edge.2));
                }
            }
        }
    }
    let white_surface = texture(&r_white, size);
    let top_glass = [region([48., 8., 160., 32.], [12.; 4])];
    let dark = [dark_surround[0], dark_surround[1], dark_surround[2], 1.];
    for turns in 0..4u32 {
        let mut presenter = ViewportPresenter::for_renderer(&r_white, FORMAT);
        presenter.set_surface_rotation(turns);
        presenter.set_backdrop(&r_white, &top_glass, Default::default(), false);
        let probe = rotate_box([64, 10, 128, 4], turns);
        let mut samples = Vec::new();
        for step in -8i32..=24 {
            let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., step as f32] };
            pollster::block_on(presenter.prepare(&r_white)).unwrap();
            presenter.present(&r_white, &white_surface.create_view(&Default::default()), v, dark).unwrap();
            let bytes = crate::layer_tests::page_bytes(&r_white, &white_surface);
            samples.push((step, sample_box(&bytes, probe)));
        }
        let span = max_delta(samples.first().unwrap().1, samples.last().unwrap().1);
        let worst = samples.windows(2).map(|w| (max_delta(w[1].1, w[0].1), w[0].0, w[1].0))
            .max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        if span < 80.0 || worst.0 > 7.0 {
            failures.push(format!("white turns={turns}: span={span:.1} worst={:.1}({}->{})", worst.0, worst.1, worst.2));
        }
    }
    assert!(failures.is_empty(), "Window-edge glass discontinuities:\n{}", failures.join("\n"));
}

#[test]
fn contrast_switcher_stays_continuous_when_white_paper_pans_under_it_in_1px_steps() {
    let size = [256, 256];
    let r_white = solid_paper_doc([1., 1., 1., 1.]);
    let surface = texture(&r_white, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let light_surround = [decode(184), decode(184), decode(184), 1.];
    let dark_surround = [decode(51), decode(51), decode(51), 1.];
    let mut failures = Vec::new();
    for (label, rule, options, surround, expect_paper, expect_surround) in [
        ("light-sw", [0.302748, 0.32, 0.32, -0.0812], SURROUND_ONLY, light_surround, 255.0f32, 210.0f32),
        ("dark-sw", [0.985383, -0.32, 0.32, -0.0199], SURROUND_ONLY, dark_surround, 148.0f32, 46.0f32),
        ("light-hv", [0.302748, 0.32, 0.32, 0.0438], PROBED, light_surround, 239.0f32, 170.0f32),
    ] {
        let switcher = [region([48., 8., 160., 32.], [12.; 4]).with_contrast(rule, options)];
        for continuous in [false, true] {
            let mut presenter = ViewportPresenter::for_renderer(&r_white, FORMAT);
            presenter.set_backdrop(&r_white, &switcher, Default::default(), false);
            let mut top_samples = Vec::new();
            let mut mid_samples = Vec::new();
            for step in -40i32..=80 {
                let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., step as f32] };
                if !continuous {
                    presenter = ViewportPresenter::for_renderer(&r_white, FORMAT);
                    presenter.set_backdrop(&r_white, &switcher, Default::default(), false);
                }
                pollster::block_on(presenter.prepare(&r_white)).unwrap();
                presenter.present(&r_white, &surface.create_view(&Default::default()), v, surround).unwrap();
                let bytes = crate::layer_tests::page_bytes(&r_white, &surface);
                top_samples.push((step, sample_rgb_box(&bytes, size[0], [64, 10, 128, 4])));
                mid_samples.push((step, sample_rgb_box(&bytes, size[0], [64, 22, 128, 4])));
            }
            for (part, samples) in [("top", &top_samples), ("mid", &mid_samples)] {
                let first = samples.first().unwrap().1;
                let last = samples.last().unwrap().1;
                let worst = samples.windows(2)
                    .map(|w| (max_rgb_delta(w[1].1, w[0].1), w[0].0, w[1].0))
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap();
                if max_rgb_delta(first, [expect_paper; 3]) > 2.5
                    || max_rgb_delta(last, [expect_surround; 3]) > 2.5
                    || worst.0 > 13.0
                {
                    failures.push(format!(
                        "{label} {part} cont={continuous}: first={first:.1?} (want {expect_paper:.0}) last={last:.1?} (want {expect_surround:.0}) worst={:.1}({}->{})",
                        worst.0, worst.1, worst.2
                    ));
                }
            }
        }
    }

    for (theme, sw_rule, plain_rule, surround, want_surround) in [
        ("light", [0.302748, 0.32, 0.32, -0.0812], [0.302748, 0.32, 0.32, 0.0], light_surround, 210.0f32),
        ("dark", [0.985383, -0.32, 0.32, -0.0199], [0.985383, -0.32, 0.32, 0.0], dark_surround, 46.0f32),
    ] {
        for (paper_name, paper_rgba) in [
            ("white", [1.0, 1.0, 1.0, 1.0]),
            ("yellow", [1.0, 0.92, 0.0, 1.0]),
            ("black", [0.0, 0.0, 0.0, 1.0]),
        ] {
            let r_doc = solid_paper_doc(paper_rgba);
            let surf = texture(&r_doc, size);
            let sw = [region([48., 8., 160., 32.], [12.; 4]).with_contrast(sw_rule, SURROUND_ONLY)];
            let plain = [region([48., 8., 160., 32.], [12.; 4]).with_contrast(plain_rule, PROBED)];
            let present_once = |regions: &[BackdropRegion], doc_to_surf: [f32; 6]| -> Vec<u8> {
                let mut presenter = ViewportPresenter::for_renderer(&r_doc, FORMAT);
                presenter.set_backdrop(&r_doc, regions, Default::default(), false);
                pollster::block_on(presenter.prepare(&r_doc)).unwrap();
                let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: doc_to_surf };
                presenter.present(&r_doc, &surf.create_view(&Default::default()), v, surround).unwrap();
                crate::layer_tests::page_bytes(&r_doc, &surf)
            };
            let sw_over = sample_rgb_box(&present_once(&sw, [1., 0., 0., 1., 0., -40.]), size[0], [64, 16, 128, 12]);
            let plain_over = sample_rgb_box(&present_once(&plain, [1., 0., 0., 1., 0., -40.]), size[0], [64, 16, 128, 12]);
            if max_rgb_delta(sw_over, plain_over) > 1.5 {
                failures.push(format!("{theme} {paper_name}: over-paper switcher {sw_over:.1?} != plain glass {plain_over:.1?}"));
            }
            let half = present_once(&sw, [1., 0., 0., 1., 128., -40.]);
            let left_surround = sample_rgb_box(&half, size[0], [54, 16, 16, 12]);
            let right_paper = sample_rgb_box(&half, size[0], [180, 16, 16, 12]);
            if max_rgb_delta(left_surround, [want_surround; 3]) > 2.5 {
                failures.push(format!("{theme} {paper_name} half: surround side {left_surround:.1?} != {want_surround:.0}"));
            }
            if max_rgb_delta(right_paper, plain_over) > 2.5 {
                failures.push(format!("{theme} {paper_name} half: paper side {right_paper:.1?} != plain glass {plain_over:.1?}"));
            }
            let angle = 0.45f32;
            let (cs, sn) = (angle.cos(), angle.sin());
            let rot_mat = [cs, sn, -sn, cs, 140., -40.];
            let rot_sw = present_once(&sw, rot_mat);
            let rot_plain = present_once(&plain, rot_mat);
            let rot_left = sample_rgb_box(&rot_sw, size[0], [54, 16, 12, 12]);
            let rot_right_sw = sample_rgb_box(&rot_sw, size[0], [184, 16, 12, 12]);
            let rot_right_plain = sample_rgb_box(&rot_plain, size[0], [184, 16, 12, 12]);
            if max_rgb_delta(rot_left, [want_surround; 3]) > 3.0 {
                failures.push(format!("{theme} {paper_name} rotated: surround side {rot_left:.1?} != {want_surround:.0}"));
            }
            if max_rgb_delta(rot_right_sw, rot_right_plain) > 3.0 {
                failures.push(format!("{theme} {paper_name} rotated: paper side {rot_right_sw:.1?} != plain {rot_right_plain:.1?}"));
            }
        }
    }
    assert!(failures.is_empty(), "White-paper switcher contrast discontinuities:\n{}", failures.join("\n"));
}

#[test]
fn panel_glass_colour_is_stronger_on_light_glass_and_never_flattens_or_jumps() {
    let size = [64, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let saturation = |rgb: [u8; 4]| {
        let linear = rgb.map(|v| {
            let v = f32::from(v) / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        let lms = [[0.4122215, 0.5363325, 0.051446], [0.2119035, 0.6806995, 0.107397], [0.0883025, 0.2817188, 0.6299787]]
            .map(|row| (row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2]).cbrt());
        let lab = [[0.2104543, 0.7936178, -0.004072], [1.9779985, -2.4285922, 0.4505937], [0.025904, 0.7827718, -0.8086758]]
            .map(|row| row[0] * lms[0] + row[1] * lms[1] + row[2] * lms[2]);
        (lab[0], lab[1].hypot(lab[2]) / lab[0])
    };
    let glass = |artwork: [u8; 4], rule: [f32; 4], options: [f32; 4]| -> Vec<u8> {
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &[region([0., 0., 64., 64.], [12.; 4]).with_contrast(rule, options)], Default::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        let s = [decode(artwork[0]), decode(artwork[1]), decode(artwork[2]), 1.];
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), s).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let px = |bytes: &[u8]| -> [u8; 4] { bytes[((32 * size[0] + 32) * 4) as usize..][..4].try_into().unwrap() };
    let sand = [230, 200, 110, 255];
    let [(light_l, light), (dark_l, dark)] = [
        ([0.302748, 0.32, 0.32, -0.1], [0.6, 2., 0.475, 0.]),
        ([0.985383, -0.32, 0.32, -0.1], [0.6, 2., 0.65, 0.]),
    ].map(|(rule, opts)| saturation(px(&glass(sand, rule, opts))));
    assert!(light_l > 0.9 && dark_l < 0.6, "rules land far apart: {light_l} and {dark_l}");
    assert!((1.5..2.2).contains(&(light / dark)), "light glass {light} vs dark glass {dark}");
    let cream = glass([240, 190, 90, 255], [0.302748, 0.32, 0.583357, -0.163502], [0.6, 2., 0.475, 0.04]);
    assert!(cream.chunks(4).any(|p| p[0] < 255) && saturation(px(&cream)).1 > 0.03, "cream flattened: {:?}", px(&cream));
    let [black, blue] = [[0, 0, 0, 255], [0, 0, 1, 255]]
        .map(|a| px(&glass(a, [0.985383, -0.32, 0.550084, 0.054207], [0.6, 2., 0.65, 0.315299])));
    assert!(black.iter().zip(blue).all(|(a, b)| a.abs_diff(b) <= 8), "black={black:?} blue={blue:?}");
}

#[test]
fn contrast_glass_changes_smoothly_across_a_saturated_ramp() {
    let size = [64, 64];
    let r = document(size);
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_backdrop(&r, &[region([0., 0., 64., 64.], [12.; 4]).with_contrast(LIGHT, PROBED)], Default::default(), false);
    let mut previous: Option<(u8, [u8; 4])> = None;
    for blue in 200..=255u8 {
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface.create_view(&Default::default()), view(size, -4096.), [decode(195), 0., decode(blue), 1.]).unwrap();
        let bytes = crate::layer_tests::page_bytes(&r, &surface);
        let got: [u8; 4] = bytes[((32 * size[0] + 32) * 4) as usize..][..4].try_into().unwrap();
        if let Some((before, last)) = previous {
            let jump = got.iter().zip(last).map(|(g, l)| g.abs_diff(l)).max().unwrap();
            assert!(jump <= 4, "blue {before} -> {blue}: {last:?} -> {got:?}");
        }
        previous = Some((blue, got));
    }
}

#[test]
fn contrast_glass_blends_step_direction_continuously_across_the_clipping_band() {
    let size = [64, 128];
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    for (name, rule, base, ramp, expect_start, expect_end) in [
        ("light-sw", [0.302748, 0.32, 0.32, -0.0812], 184u8, (184u8..=255).step_by(2).collect::<Vec<_>>(), 210u8, 159u8),
        ("dark-hv", [0.985383, -0.32, 0.32, 0.0566], 51u8, (128u8..=200).step_by(2).collect::<Vec<_>>(), 66u8, 36u8),
    ] {
        let mut samples = Vec::new();
        let bg = decode(base);
        for edge in ramp {
            let e = decode(edge);
            let r = solid_paper_doc([e, e, e, 1.]);
            let surface = texture(&r, size);
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_backdrop(&r, &[region([0., 0., 64., 128.], [12.; 4]).with_contrast(rule, PROBED)], Default::default(), false);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., -200.] };
            presenter.present(&r, &surface.create_view(&Default::default()), v, [bg, bg, bg, 1.]).unwrap();
            let bytes = crate::layer_tests::page_bytes(&r, &surface);
            let got = bytes[((112 * size[0] + 32) * 4) as usize];
            samples.push((edge, got));
        }
        assert!(samples.first().unwrap().1.abs_diff(expect_start) <= 4, "{name}: start {:?}, want {expect_start}", samples.first());
        assert!(samples.last().unwrap().1.abs_diff(expect_end) <= 4, "{name}: end {:?}, want {expect_end}", samples.last());
        let worst = samples.windows(2).map(|w| (w[1].1.abs_diff(w[0].1), w[0].0, w[1].0, w[0].1, w[1].1))
            .max_by_key(|t| t.0).unwrap();
        assert!(worst.0 <= 12, "{name}: discontinuous contrast blend across edge {} -> {}: {} -> {} (jump {})",
            worst.1, worst.2, worst.3, worst.4, worst.0);
    }
}

#[test]
fn moving_bridge_mesh_damage_scoped_body_slots_pinned_and_rotated() {
    let rect = |x, y, w, h| PixelRect::new(x, y, x + w, y + h);
    let bridge_a = [
        (BackdropRegion::triangle([10., 10., 30., 10., 10., 20.], 7).with_mesh_id(77), rect(10, 10, 20, 10)),
        (BackdropRegion::triangle([10., 20., 30., 10., 30., 20.], 7).with_mesh_id(77), rect(10, 10, 20, 10)),
    ];
    let bridge_b = [
        (BackdropRegion::triangle([18., 10., 38., 10., 18., 20.], 7).with_mesh_id(77), rect(18, 10, 20, 10)),
        (BackdropRegion::triangle([18., 20., 38., 10., 38., 20.], 7).with_mesh_id(77), rect(18, 10, 20, 10)),
    ];
    let bystander = (region([200., 10., 40., 40.], [8.; 4]), rect(200, 10, 40, 40));
    let mut repaint = Vec::new();
    repaint_changed_regions(&[bridge_a[0], bridge_a[1], bystander], &[bridge_b[0], bridge_b[1], bystander], &mut repaint);
    assert_eq!(repaint, vec![rect(10, 10, 20, 10), rect(18, 10, 20, 10)], "moving bridge mesh repaints only old and new union bounds");

    let probed_clipped = (
        region([10., 10., 80., 30.], [6.; 4])
            .with_contrast([0.302748, 0.32, 0.32, -0.0812], PROBED)
            .with_probe([10., 10., 80., 30.])
            .with_clip([10., 10., 30., 30.], [0.; 4]),
        rect(10, 10, 30, 30),
    );
    let mut probe_repaint = Vec::new();
    repaint_changed_glass(&[probed_clipped], [200, 200], &[rect(10, 10, 80, 30)], &[rect(60, 12, 12, 12)], &mut probe_repaint);
    assert!(probe_repaint.contains(&rect(10, 10, 30, 30)), "change inside unclipped probe repaints clipped body: {probe_repaint:?}");

    let rule_for = |i: u32| ([0.302748, 0.32, 0.32 + 0.02 * i as f32, 0.], [0.6, 2., 0., 0.]);
    let mut slots = [None; BODY_LAYERS];
    let mut settled: Vec<_> = (0..3).map(|i| {
        let (r, o) = rule_for(i);
        region([10. + i as f32 * 50., 10., 40., 40.], [6.; 4]).with_contrast(r, o)
    }).collect();
    let entered = assign_body_slots(&mut slots, &mut settled, true);
    assert_eq!(entered, [true, true, true]);
    let pinned_slots = slots;
    let (new_r, new_o) = rule_for(9);
    let mut moving = settled.clone();
    moving.push(region([0., 0., 300., 300.], [6.; 4]).with_contrast(new_r, new_o));
    let entered_while_moving = assign_body_slots(&mut slots, &mut moving, false);
    assert_eq!(entered_while_moving, [false; BODY_LAYERS], "moving frames must not admit new body slots");
    assert_eq!(slots, pinned_slots, "existing body slots stay pinned while moving");
    assert_eq!(moving.last().unwrap().contrast_options[1], 2., "unslotted moving contrast region evaluates directly");

    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let surround = [decode(184), decode(184), decode(184), 1.];
    let r = solid_paper_doc([1., 1., 1., 1.]);
    let light_rule = [0.302748, 0.32, 0.32, -0.0812];
    let regions = vec![
        region([6., 6., 44., 26.], [8.; 4])
            .with_contrast(light_rule, PROBED)
            .with_probe([6., 6., 44., 26.])
            .with_clip([10., 8., 32., 20.], [4., 6., 2., 8.]),
        region([6., 42., 40., 36.], [-8., 8., 8., -8.])
            .with_contrast(light_rule, [0.6, 2., 0., 0.]),
        BackdropRegion::arc([72., 66.], 14., 8., 0.2, 2.1).with_round_caps(true),
        BackdropRegion::arc([106., 66.], 14., 8., 0.5, 1.9).with_round_caps(false),
        BackdropRegion::triangle([58., 8., 88., 8., 58., 30.], 7)
            .with_contrast(light_rule, PROBED)
            .with_probe([58., 8., 30., 22.])
            .with_clip([60., 10., 24., 18.], [2.; 4])
            .with_mesh_id(5),
        region([92., 8., 32., 24.], [6.; 4]).with_contrast(light_rule, SURROUND_ONLY),
    ];
    for (logical, max_diff) in [([128u32, 96u32], 2u8), ([129u32, 97u32], 6u8)] {
        let v = ViewState { width_px: logical[0], height_px: logical[1], document_to_surface: [1., 0., 0., 1., 108., 0.] };
        let render_turn = |turns: u32| -> Vec<u8> {
            let buf = if turns % 2 == 1 { [logical[1], logical[0]] } else { logical };
            let surf = texture(&r, buf);
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_surface_rotation(turns);
            presenter.set_backdrop(&r, &regions, Default::default(), false);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter.present(&r, &surf.create_view(&Default::default()), v, surround).unwrap();
            let raw = crate::layer_tests::page_bytes(&r, &surf);
            let mut unrotated = vec![0u8; (logical[0] * logical[1] * 4) as usize];
            for y in 0..logical[1] {
                for x in 0..logical[0] {
                    let (bx, by) = match turns {
                        1 => (logical[1] - 1 - y, x),
                        2 => (logical[0] - 1 - x, logical[1] - 1 - y),
                        3 => (y, logical[0] - 1 - x),
                        _ => (x, y),
                    };
                    let src = ((by * buf[0] + bx) * 4) as usize;
                    let dst = ((y * logical[0] + x) * 4) as usize;
                    unrotated[dst..dst + 4].copy_from_slice(&raw[src..src + 4]);
                }
            }
            unrotated
        };
        let ref0 = render_turn(0);
        for turns in 1..4 {
            let got = render_turn(turns);
            let mut worst = (0u8, 0u32, 0u32);
            for y in 0..logical[1] {
                for x in 0..logical[0] {
                    let i = ((y * logical[0] + x) * 4) as usize;
                    let d = (0..3).map(|c| ref0[i + c].abs_diff(got[i + c])).max().unwrap();
                    if d > worst.0 { worst = (d, x, y); }
                }
            }
            assert!(worst.0 <= max_diff, "turn {turns} diverged from turn 0 on extent {logical:?}: worst={} at ({},{})", worst.0, worst.1, worst.2);
        }
    }
}

#[test]
fn blur_interior_clipping_excludes_other_outlines_and_covers_each_region() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [128u32, 96u32];
    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    let mut uploads = crate::Uploads::new(&r.device, 16 * 1024);
    blur.placed = vec![
        region([10., 10., 60., 50.], [8.; 4]),
        region([24., 22., 24., 20.], [4.; 4]),
        region([70., 10., 44., 50.], [8.; 4]),
        region([40., 36., 50., 44.], [6.; 4]).with_clip([44., 40., 38., 36.], [4.; 4]),
        region([88., 66., 30., 24.], [4.; 4]),
        region([10., 68., 30., 20.], [4.; 4]).with_strength(0.),
        region([120., 80., 0., 0.], [4.; 4]),
        region([14., 14., 36., 32.], [6.; 4]).with_contrast([0.3, 0.3, 0.3, 0.], [0.6, 4., 0., 0.]),
    ];
    let mut enc = r.device().create_command_encoder(&Default::default());
    blur.prepare(r.device(), &mut uploads, &mut enc, extent).unwrap();
    uploads.finish_raw(&enc);
    r.queue().submit([enc.finish()]);
    let _ = r.device().poll(wgpu::PollType::wait_indefinitely());

    let outlines: Vec<PixelRect> = blur.placed.iter().map(|reg| {
        if reg.shape[1] == 0. { return PixelRect::EMPTY; }
        let o = rect_to_pixels(reg.bounds, extent, 1.);
        if reg.has_clip() { o.intersect(rect_to_pixels(reg.clip_rect, extent, 1.)) } else { o }
    }).collect();
    assert!(!blur.interiors.is_empty());
    for &(rect, _) in &blur.interiors {
        let owners = outlines.iter().filter(|o| !o.intersect(rect).is_empty()).count();
        assert_eq!(owners, 1, "interior {rect:?} must not overlap any other region's outline");
    }
    let all_pieces: Vec<PixelRect> = blur.interiors.iter().map(|(r, _)| *r)
        .chain(blur.edge_areas.iter().map(|(r, _, _)| *r))
        .collect();
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let p = PixelRect::new(x, y, x + 1, y + 1);
            let expected = outlines.iter().filter(|o| !o.intersect(p).is_empty()).count();
            let covered = all_pieces.iter().filter(|a| !a.intersect(p).is_empty()).count();
            assert_eq!(covered, expected, "pixel ({x},{y}): covered {covered} times, expected {expected}");
        }
    }
}

#[test]
fn prepare_on_separate_regions_allocates_in_proportion_to_regions() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [2560u32, 1600u32];
    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    let mut uploads = crate::Uploads::new(&r.device, 64 * 1024);
    blur.placed = (0..64)
        .map(|i| region([16. + (i % 16) as f32 * 150., 16. + (i / 16) as f32 * 150., 120., 120.], [12.; 4]))
        .collect();
    {
        let mut enc = r.device().create_command_encoder(&Default::default());
        blur.prepare(r.device(), &mut uploads, &mut enc, extent).unwrap();
        uploads.finish_raw(&enc);
        r.queue().submit([enc.finish()]);
        let _ = r.device().poll(wgpu::PollType::wait_indefinitely());
    }
    blur.uploaded.store(false, Ordering::Release);
    let mut enc = r.device().create_command_encoder(&Default::default());
    let (res, allocs) = allocations::count_heap_allocs(|| {
        blur.prepare(r.device(), &mut uploads, &mut enc, extent)
    });
    res.unwrap();
    uploads.finish_raw(&enc);
    r.queue().submit([enc.finish()]);
    let _ = r.device().poll(wgpu::PollType::wait_indefinitely());
    assert!(blur.interiors.len() >= 64);
    assert!(allocs <= 64 * 4, "prepare on 64 separate regions must allocate O(N), got {allocs}");
}

#[test]
fn moving_picture_with_ordinary_glass_issues_one_uniform_copy_per_change() {
    let size = [256, 128];
    let r = document(size);
    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    blur.set_regions(&[region([32., 16., 128., 64.], [12.; 4])]);
    let mut uploads = crate::Uploads::new(&r.device, 64 * 1024);
    let mut run = |tx: f32, moved: bool, damage: Option<&[PixelRect]>| -> (u64, [u64; 2]) {
        let before = crate::test_support::PassCounts::snapshot();
        let mut enc = r.device().create_command_encoder(&Default::default());
        blur.encode(
            &r, &mut enc, &mut uploads, size, 0,
            layer_core::Affine([1., 0., 0., 1., tx, 0.]), size, moved, damage,
            |_, _, _| {}, None, &mut Vec::new(),
        ).unwrap();
        let writes = crate::test_support::PassCounts::snapshot().delta(before).buffer_writes;
        uploads.finish_raw(&enc);
        r.queue().submit([enc.finish()]);
        let _ = r.device().poll(wgpu::PollType::wait_indefinitely());
        (writes, blur.frames())
    };
    let (_, frames) = run(0., false, None);
    assert_eq!(frames, [1, 0]);
    let (reproj_writes, frames) = run(4., true, None);
    assert_eq!(frames, [1, 1], "a short move reprojects the cached blur");
    assert_eq!(reproj_writes, 1, "reprojection must issue one uniform copy");
    let (settle_writes, frames) = run(8., false, Some(&[]));
    assert_eq!(frames, [2, 1], "settling refreshes the blur and resets reprojection");
    assert_eq!(settle_writes, 1, "updating paper axes and resetting reprojection together must issue one uniform copy");
    let (axes_writes, _) = run(12., false, None);
    assert_eq!(axes_writes, 1, "updating paper axes must issue one uniform copy");
}

#[test]
fn contrast_glass_arc_renders_the_same_body_as_a_rounded_region_over_the_same_backdrop() {
    let size = [256, 128];
    let r = document(size);
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let at = |bytes: &[u8], x: u32, y: u32| -> [u8; 3] { bytes[((y * size[0] + x) * 4) as usize..][..3].try_into().unwrap() };
    let raw = present(&r, &mut presenter, &surface, 0.);
    let half = std::f32::consts::FRAC_PI_2;
    let arc_shape = BackdropRegion::arc([128., 64.], 24., 16., -half, 2. * half);
    let rule = [0.302748, 0.32, 0.32, -0.1635];
    let fixed = [0.6, 2., 0.35, 0.04];
    presenter.set_backdrop(&r, &[arc_shape], Default::default(), false);
    let plain_arc = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[region([64., 32., 128., 64.], [12.; 4]).with_contrast(rule, fixed)], Default::default(), false);
    let rounded = present(&r, &mut presenter, &surface, 0.);
    presenter.set_backdrop(&r, &[arc_shape.with_contrast(rule, fixed)], Default::default(), false);
    let contrast_arc = present(&r, &mut presenter, &surface, 0.);
    for (x, y) in [(128, 40), (152, 64), (128, 88)] {
        let (got, want, plain) = (at(&contrast_arc, x, y), at(&rounded, x, y), at(&plain_arc, x, y));
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2),
            "fixed ({x},{y}): contrast arc {got:?} must match rounded region {want:?}");
        assert!(got.iter().zip(plain).any(|(a, b)| a.abs_diff(b) > 10),
            "fixed ({x},{y}): contrast arc {got:?} must differ from plain arc {plain:?}");
    }
    for (x, y) in [(104, 64), (128, 64)] {
        assert_eq!(at(&contrast_arc, x, y), at(&raw, x, y), "({x},{y}) is outside the arc");
    }
    let switcher = [0.97, 0.32, 0.32, 0.0199];
    presenter.set_backdrop(&r, &[region([64., 32., 128., 64.], [12.; 4]).with_contrast(switcher, SURROUND_ONLY)], Default::default(), false);
    let rounded_sw = present(&r, &mut presenter, &surface, -4096.);
    presenter.set_backdrop(&r, &[arc_shape.with_contrast(switcher, SURROUND_ONLY)], Default::default(), false);
    let arc_sw = present(&r, &mut presenter, &surface, -4096.);
    for (x, y) in [(128, 40), (152, 64), (128, 88)] {
        let (got, want) = (at(&arc_sw, x, y), at(&rounded_sw, x, y));
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2),
            "surround-only ({x},{y}): contrast arc {got:?} must match rounded region {want:?}");
    }
}

#[test]
fn cached_surround_step_body_matches_per_pixel_across_paper_edge_and_ramps() {
    let size = [256u32, 256u32];
    let doc_size = [128u32, 128u32];
    let mut artwork = Artwork::new(doc_size).unwrap();
    let (layer, _) = crate::test_support::add_paint(&mut artwork, "Ramp", doc_size);
    let ramp = layer_core::color::source::rgba8_source(doc_size, |x, y| {
        let r = (x * 255 / (doc_size[0] - 1)) as u8;
        let g = (60 + y * 150 / (doc_size[1] - 1)) as u8;
        let b = (220 - x * 160 / (doc_size[0] - 1)) as u8;
        [r, g, b, 255]
    });
    let OccurrenceContent::Paint(paint) = artwork.occurrences.get(layer).unwrap().content else { unreachable!() };
    artwork.paint.get_mut(paint).unwrap().base = Some(PaintBase::new(ramp.into()));
    let index = Arc::new(SceneIndex::build(&artwork).unwrap());
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket {
        view: view(size, 0.),
        reset_layers: true,
        ..packet(SceneView::new(&artwork, &index), doc_size)
    });
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let light_surround = [decode(184), decode(184), decode(184), 1.];
    let dark_surround = [decode(51), decode(51), decode(51), 1.];
    let half = std::f32::consts::FRAC_PI_2;
    let angle = 0.45f32;
    let (cs, sn) = (angle.cos(), angle.sin());
    let cameras: [(&str, [f32; 6]); 4] = [
        ("paper-ramp", [2., 0., 0., 2., 0., 0.]),
        ("surround", [1., 0., 0., 1., -4096., 0.]),
        ("vertical-edge", [1., 0., 0., 1., 0., 0.]),
        ("rotated-edge", [cs, sn, -sn, cs, 96., -20.]),
    ];

    for (theme, rule, surround, min_step) in [
        ("light", [0.302748, 0.32, 0.32, -0.0812], light_surround, 10u8),
        ("dark", [0.985383, -0.32, 0.32, 0.0199], dark_surround, 4u8),
    ] {
        let pill = region([48., 16., 160., 40.], [12.; 4]).with_contrast(rule, SURROUND_ONLY);
        let bubble = BackdropRegion::rounded([64., 68., 56., 56.], [28.; 4], BackdropRegion::CIRCULAR)
            .with_contrast(rule, SURROUND_ONLY);
        let arc = BackdropRegion::arc([152., 96.], 20., 14., -half, 2. * half)
            .with_contrast(rule, SURROUND_ONLY);
        let cached_regions = vec![pill, bubble, arc];
        let mut probe_slots = [None; BODY_LAYERS];
        let mut check = cached_regions.clone();
        assign_body_slots(&mut probe_slots, &mut check, true);
        assert!(check.iter().all(|reg| reg.contrast_options[1] >= 4.),
            "{theme}: surround-step regions must enter a body slot: {:?}", check.iter().map(|r| r.contrast_options[1]).collect::<Vec<_>>());

        let mut per_pixel_regions = cached_regions.clone();
        for i in 0..BODY_LAYERS {
            per_pixel_regions.push(region([8., 144., 240., 104.], [8.; 4])
                .with_contrast(LIGHT, [0.6 + 0.01 * i as f32, 1., 0., 0.]));
        }
        let render = |regions: &[BackdropRegion], mat: [f32; 6]| -> Vec<u8> {
            let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
            presenter.set_backdrop(&r, regions, Default::default(), false);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: mat };
            presenter.present(&r, &surface.create_view(&Default::default()), v, surround).unwrap();
            crate::layer_tests::page_bytes(&r, &surface)
        };
        let px = |bytes: &[u8], x: u32, y: u32| -> [u8; 3] {
            bytes[((y * size[0] + x) * 4) as usize..][..3].try_into().unwrap()
        };
        let samples = [
            (64, 36), (104, 36), (128, 36), (152, 36), (192, 36),
            (78, 96), (92, 96), (106, 96),
            (152, 76), (172, 96), (152, 116),
        ];
        let mut paper_center = [0u8; 3];
        let mut surround_center = [0u8; 3];
        for (label, mat) in cameras {
            let cached = render(&cached_regions, mat);
            let per_pixel = render(&per_pixel_regions, mat);
            if label == "paper-ramp" { paper_center = px(&cached, 128, 36); }
            if label == "surround" { surround_center = px(&cached, 128, 36); }
            for (x, y) in samples {
                let (c, p) = (px(&cached, x, y), px(&per_pixel, x, y));
                let diff = (0..3).map(|k| c[k].abs_diff(p[k])).max().unwrap();
                assert!(diff <= 3,
                    "{theme} {label} ({x},{y}): cached {c:?} differs from per-pixel {p:?} by {diff}");
            }
        }
        let step_diff = (0..3).map(|k| paper_center[k].abs_diff(surround_center[k])).max().unwrap();
        assert!(step_diff >= min_step,
            "{theme}: cached surround {surround_center:?} and paper {paper_center:?} must differ by >= {min_step}");
    }
}

#[test]
fn cached_surround_step_body_refreshes_on_camera_move_hold_settle_and_extent_change() {
    let size = [256u32, 128u32];
    let r = solid_paper_doc([1., 1., 1., 1.]);
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let surround = [decode(184), decode(184), decode(184), 1.];
    let light_sw = [0.302748, 0.32, 0.32, -0.0812];
    let bubble = BackdropRegion::rounded([48., 32., 64., 64.], [32.; 4], BackdropRegion::CIRCULAR)
        .with_contrast(light_sw, SURROUND_ONLY);
    let pill = region([132., 40., 96., 40.], [12.; 4]).with_contrast(light_sw, SURROUND_ONLY);
    let regions = [bubble, pill];

    let fresh_at = |mat: [f32; 6]| -> Vec<u8> {
        let mut p = ViewportPresenter::for_renderer(&r, FORMAT);
        p.set_backdrop(&r, &regions, Default::default(), false);
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &surface.create_view(&Default::default()),
            ViewState { width_px: size[0], height_px: size[1], document_to_surface: mat }, surround).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let present_mat = |p: &mut ViewportPresenter, mat: [f32; 6]| -> Vec<u8> {
        pollster::block_on(p.prepare(&r)).unwrap();
        p.present(&r, &surface.create_view(&Default::default()),
            ViewState { width_px: size[0], height_px: size[1], document_to_surface: mat }, surround).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let px = |bytes: &[u8], x: u32, y: u32| -> [u8; 3] {
        bytes[((y * size[0] + x) * 4) as usize..][..3].try_into().unwrap()
    };
    let mut continuous = ViewportPresenter::for_renderer(&r, FORMAT);
    continuous.set_backdrop(&r, &regions, Default::default(), false);
    let start = [1., 0., 0., 1., 0., 0.];
    let _ = present_mat(&mut continuous, start);
    for step in [12., 24., 36., 48.] {
        let _ = present_mat(&mut continuous, [1., 0., 0., 1., step, 0.]);
    }
    let pinched = [0.6, 0., 0., 0.6, 120., 0.];
    let _ = present_mat(&mut continuous, pinched);
    let settled_pinch = present_mat(&mut continuous, pinched);
    let expected_pinch = fresh_at(pinched);
    for (x, y) in [(80, 64), (180, 60)] {
        let (got, want) = (px(&settled_pinch, x, y), px(&expected_pinch, x, y));
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3),
            "pinch settle ({x},{y}): got {got:?}, want {want:?}");
    }
    let angle = 0.35f32;
    let rotated = [angle.cos(), angle.sin(), -angle.sin(), angle.cos(), 110., -10.];
    let _ = present_mat(&mut continuous, rotated);
    continuous.set_backdrop(&r, &regions, Default::default(), true);
    let _ = present_mat(&mut continuous, [1., 0., 0., 1., 180., 0.]);
    continuous.set_backdrop(&r, &regions, Default::default(), false);
    let released = present_mat(&mut continuous, [1., 0., 0., 1., 180., 0.]);
    let expected_rel = fresh_at([1., 0., 0., 1., 180., 0.]);
    for (x, y) in [(80, 64), (180, 60)] {
        let (got, want) = (px(&released, x, y), px(&expected_rel, x, y));
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3),
            "hold release ({x},{y}): got {got:?}, want {want:?}");
    }

    let mut blur = BackdropBlur::new(&r.device, FORMAT);
    pollster::block_on(r.compilation.prepare_all(blur.pipelines())).unwrap();
    blur.set_regions(&[bubble]);
    let mut uploads = crate::Uploads::new(&r.device, 64 * 1024);
    let mut run_ext = |blur: &mut BackdropBlur, doc_ext: [u32; 2], damage: Option<&[PixelRect]>| -> Vec<PixelRect> {
        let mut enc = r.device().create_command_encoder(&Default::default());
        let mut repaint = Vec::new();
        blur.encode(&r, &mut enc, &mut uploads, size, 0, layer_core::Affine::IDENTITY, doc_ext, false, damage,
            |_, pass, _| {
                pass.set_scissor_rect(0, 0, 1, 1);
            }, None, &mut repaint).unwrap();
        uploads.finish_raw(&enc);
        r.queue().submit([enc.finish()]);
        let _ = r.device().poll(wgpu::PollType::wait_indefinitely());
        repaint
    };
    let _ = run_ext(&mut blur, [256, 128], None);
    assert_eq!(blur.frames(), [1, 0]);
    assert!(blur.body_rules.iter().any(Option::is_some), "surround-step bubble must occupy a body slot");
    let repaint = run_ext(&mut blur, [16, 128], Some(&[]));
    assert_eq!(blur.frames(), [2, 0], "changing document_extent at the same camera must rebake cached surround body");
    assert!(repaint.iter().any(|rect| !rect.intersect(PixelRect::new(48, 32, 112, 96)).is_empty()),
        "rebaked surround bubble must be marked for repaint: {repaint:?}");
}

#[test]
fn surround_step_chroma_cut_applies_only_over_the_surround_whether_cached_or_per_pixel() {
    let size = [256u32, 128u32];
    let r = solid_paper_doc([0.9, 0.2, 0.1, 1.0]);
    let surface = texture(&r, size);
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let surround = [decode(32), decode(48), decode(72), 1.];
    let rule = [0.985383, -0.32, 0.32, 0.056];
    let cut_opts = [0.6, 3., 0.65, 0.];
    let clear_opts = SURROUND_ONLY;
    let bar = |opts| region([16., 16., 224., 48.], [12.; 4]).with_contrast(rule, opts);
    let regions_for = |opts, larger: usize| -> Vec<BackdropRegion> {
        std::iter::once(bar(opts))
            .chain((0..larger).map(|i| region([0., 80., 256., 48.], [8.; 4]).with_contrast(LIGHT, [0.6 + 0.01 * i as f32, 1., 0., 0.])))
            .collect()
    };
    let mut slots = [None; BODY_LAYERS];
    let mut cached_check = regions_for(cut_opts, 0);
    assign_body_slots(&mut slots, &mut cached_check, true);
    assert!(cached_check[0].contrast_options[1] >= 4., "target region must enter a cached body slot");
    let mut slots = [None; BODY_LAYERS];
    let mut per_pixel_check = regions_for(cut_opts, BODY_LAYERS);
    assign_body_slots(&mut slots, &mut per_pixel_check, true);
    assert_eq!(per_pixel_check[0].contrast_options[1], 3., "evicted region must stay per-pixel SurroundOnly");

    let render = |opts, larger: usize, mat: [f32; 6]| -> Vec<u8> {
        let regions = regions_for(opts, larger);
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        presenter.set_backdrop(&r, &regions, Default::default(), false);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        let v = ViewState { width_px: size[0], height_px: size[1], document_to_surface: mat };
        presenter.present(&r, &surface.create_view(&Default::default()), v, surround).unwrap();
        crate::layer_tests::page_bytes(&r, &surface)
    };
    let px = |bytes: &[u8], x: u32, y: u32| -> [u8; 3] {
        bytes[((y * size[0] + x) * 4) as usize..][..3].try_into().unwrap()
    };
    let spread = |rgb: [u8; 3]| rgb.into_iter().max().unwrap() - rgb.into_iter().min().unwrap();
    let max_diff = |a: [u8; 3], b: [u8; 3]| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();

    let surround_mat = [1., 0., 0., 1., -4096., 0.];
    let paper_mat = [2., 0., 0., 2., -128., -128.];
    let straddle_mat = [2., 0., 0., 2., 128., -128.];

    for (mode, larger) in [("cached", 0), ("per-pixel", BODY_LAYERS)] {
        let cut_sur = px(&render(cut_opts, larger, surround_mat), 128, 40);
        let clear_sur = px(&render(clear_opts, larger, surround_mat), 128, 40);
        assert!(spread(cut_sur) * 2 < spread(clear_sur),
            "{mode}: surround chroma cut must mute tinted surround: cut {cut_sur:?} vs clear {clear_sur:?}");

        let cut_pap = px(&render(cut_opts, larger, paper_mat), 128, 40);
        let clear_pap = px(&render(clear_opts, larger, paper_mat), 128, 40);
        assert!(max_diff(cut_pap, clear_pap) <= 2,
            "{mode}: full-paper pixels must match chroma_cut 0: cut {cut_pap:?} vs clear {clear_pap:?}");
        assert!(spread(cut_pap) > 80, "{mode}: red paper behind switcher must keep its colour: {cut_pap:?}");

        let cut_str = render(cut_opts, larger, straddle_mat);
        let clear_str = render(clear_opts, larger, straddle_mat);
        let (cut_left, clear_left) = (px(&cut_str, 40, 40), px(&clear_str, 40, 40));
        let (cut_right, clear_right) = (px(&cut_str, 216, 40), px(&clear_str, 216, 40));
        assert!(spread(cut_left) * 2 < spread(clear_left),
            "{mode}: straddled surround side must cut chroma: cut {cut_left:?} vs clear {clear_left:?}");
        assert!(max_diff(cut_right, clear_right) <= 2,
            "{mode}: straddled paper side must match chroma_cut 0: cut {cut_right:?} vs clear {clear_right:?}");
    }

    for (label, mat, sample) in [
        ("surround", surround_mat, (128, 40)),
        ("paper", paper_mat, (128, 40)),
        ("straddle-surround", straddle_mat, (40, 40)),
        ("straddle-paper", straddle_mat, (216, 40)),
    ] {
        let cached = px(&render(cut_opts, 0, mat), sample.0, sample.1);
        let per_pixel = px(&render(cut_opts, BODY_LAYERS, mat), sample.0, sample.1);
        assert!(max_diff(cached, per_pixel) <= 3,
            "{label}: cached {cached:?} differs from per-pixel {per_pixel:?}");
    }
}

#[test]
fn encode_ui_blurs_elevated_backdrop_over_chrome_without_still_or_artwork() {
    let size = [64u32, 64];
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let surface = texture(&r, size);
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    let chrome = r.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("two-tone gallery chrome"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let pixels: Vec<u8> = (0..size[1]).flat_map(|_| (0..size[0]).flat_map(|x| {
        if x < size[0] / 2 { [220u8, 40, 40, 255] } else { [40u8, 40, 220, 255] }
    })).collect();
    r.queue().write_texture(
        chrome.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
    let shader = r.device().create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("two-tone gallery overlay"),
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { let c = array(vec2(-1.,-1.), vec2(3.,-1.), vec2(-1.,3.)); return vec4(c[i], 0., 1.); }\n\
             @fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> { if p.x < 32.0 { return vec4(220.0/255.0, 40.0/255.0, 40.0/255.0, 1.0); } return vec4(40.0/255.0, 40.0/255.0, 220.0/255.0, 1.0); }".into()
        ),
    });
    let layout = r.device().create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
    let group = r.device().create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
    let pipeline_layout = r.device().create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
    let pipeline = r.device().create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("two-tone gallery overlay"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState {
            module: &shader, entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None,
    });
    presenter.prepare_chrome(&r);
    presenter.overlay(Some((pipeline, group, chrome, vec![[0, 0, size[0], size[1]]])), [[0, 0, size[0], size[1]]]);
    presenter.set_elevated_backdrop(&r, &[vec![region([16., 16., 32., 32.], [4.; 4])]], BackdropBlurStyle::default(), false);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    for (pass, expected) in [[1, 0], [1, 1]].into_iter().enumerate() {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&r, &mut encoder, &surface.create_view(&Default::default()), view(size, 0.), false, &[]).unwrap();
        r.submit_commands([encoder.finish()]);
        assert_eq!(presenter.elevated_backdrop_frames(), expected, "pass {pass}: elevated blur computes once and reuses cached blur on unchanged gallery frame");
    }
    let px = crate::layer_tests::page_bytes(&r, &surface);
    let at = |x: u32, y: u32| {
        let i = ((y * size[0] + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };
    let left_out = at(8, 32);
    let right_out = at(56, 32);
    let seam_in = at(32, 32);
    assert!(left_out[0] > 200 && left_out[2] < 60, "sharp red outside left of mask: {left_out:?}");
    assert!(right_out[2] > 200 && right_out[0] < 60, "sharp blue outside right of mask: {right_out:?}");
    assert!(seam_in[0] > 80 && seam_in[2] > 80, "elevated mask blurs across the red/blue edge: {seam_in:?}");
}

#[test]
fn encode_ui_blurs_held_canvas_under_elevated_mask_and_invalidates_when_switching_to_gallery() {
    use crate::layer_tests::placement::{paint_document, set_source};
    let size = [64u32, 64];
    let mut document = paint_document(size, "red-held");
    set_source(&mut document, layer_core::color::source::rgba8_source(size, |_, _| [220, 30, 30, 255]));
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, crate::test_support::packet(document.scene(), size));
    let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let surface = texture(&r, size);
    let surface_view = surface.create_view(&Default::default());
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &surface_view, view(size, 0.), [0.0, 0.0, 0.0, 1.0]).unwrap();
    let held = presenter.capture_held(r.device(), r.queue()).expect("captured red held canvas");
    presenter.adopt_held(Some(held));

    flat_chrome(&r, &mut presenter, size, FORMAT, [0, 0, 0, 0]);
    presenter.set_elevated_backdrop(&r, &[vec![region([16., 16., 32., 32.], [4.; 4])]], BackdropBlurStyle::default(), false);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    for (pass, expected) in [[1, 0], [1, 1]].into_iter().enumerate() {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&r, &mut encoder, &surface_view, view(size, 0.), true, &[]).unwrap();
        r.submit_commands([encoder.finish()]);
        assert_eq!(presenter.elevated_backdrop_frames(), expected, "held pass {pass}");
    }
    let px_held = crate::layer_tests::page_bytes(&r, &surface);
    let center = ((32 * size[0] + 32) * 4) as usize;
    assert!(
        px_held[center] > 170 && px_held[center + 1] < 60 && px_held[center + 2] < 60,
        "elevated mask over held canvas must sample red held picture instead of black: {:?}",
        &px_held[center..center + 4]
    );

    for (pass, expected) in [[2, 1], [2, 2]].into_iter().enumerate() {
        let mut encoder = r.device().create_command_encoder(&Default::default());
        presenter.encode_ui(&r, &mut encoder, &surface_view, view(size, 0.), false, &[]).unwrap();
        r.submit_commands([encoder.finish()]);
        assert_eq!(presenter.elevated_backdrop_frames(), expected, "gallery pass {pass} after held switch");
    }
    let px_gallery = crate::layer_tests::page_bytes(&r, &surface);
    assert!(
        px_gallery[center] < 20 && px_gallery[center + 1] < 20 && px_gallery[center + 2] < 20,
        "switching from held canvas to gallery with unchanged chrome invalidates elevated blur once: {:?}",
        &px_gallery[center..center + 4]
    );
}

#[test]
fn encode_ui_blurs_base_glass_and_rails_over_held_canvas_with_outgoing_paper_geometry_and_invalidates() {
    use crate::layer_tests::placement::{paint_document, set_source};
    let size = [256u32, 128];
    let doc_size = [256u32, 256];
    let make_doc = |rgb: [u8; 4]| {
        let mut doc = paint_document(doc_size, "held-base-doc");
        set_source(&mut doc, layer_core::color::source::rgba8_source(doc_size, move |_, _| rgb));
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc.scene(), doc_size));
        r
    };
    let r_red = make_doc([220, 36, 36, 255]);

    let dark_surround = [0.025, 0.025, 0.025, 1.0];
    let panel_rule = [0.985383, -0.32, 0.32, 0.0];
    let sw_rule = [0.985383, -0.32, 0.32, -0.0199];
    let panel_region = region([144., 16., 96., 44.], [10.; 4]).with_contrast(panel_rule, PROBED);
    let sw_region = region([48., 8., 160., 32.], [12.; 4]).with_contrast(sw_rule, SURROUND_ONLY);
    let rail_region = BackdropRegion::rail([160., 76., 24., 44.], 172., [80., 116.], 98., 1., 1., false);
    let regions = [panel_region, sw_region, rail_region];
    let half_view = ViewState {
        width_px: size[0],
        height_px: size[1],
        document_to_surface: [1., 0., 0., 1., 128., -64.],
    };
    let identity_view = ViewState {
        width_px: size[0],
        height_px: size[1],
        document_to_surface: [1., 0., 0., 1., 0., 0.],
    };

    let ref_surf = texture(&r_red, size);
    let ref_view = ref_surf.create_view(&Default::default());
    let mut ref_presenter = ViewportPresenter::for_renderer(&r_red, FORMAT);
    ref_presenter.set_backdrop(&r_red, &regions, Default::default(), false);
    pollster::block_on(ref_presenter.prepare(&r_red)).unwrap();
    ref_presenter.present(&r_red, &ref_view, half_view, dark_surround).unwrap();
    let ref_px = crate::layer_tests::page_bytes(&r_red, &ref_surf);
    let ref_panel = sample_rgb_box(&ref_px, size[0], [160, 24, 60, 24]);
    let ref_sw_left = sample_rgb_box(&ref_px, size[0], [54, 16, 16, 12]);
    let ref_sw_right = sample_rgb_box(&ref_px, size[0], [180, 16, 16, 12]);
    let ref_rail = sample_rgb_box(&ref_px, size[0], [166, 86, 12, 20]);

    let held_red = ref_presenter.capture_held(r_red.device(), r_red.queue()).expect("captured red held");

    let mut ui_presenter = ViewportPresenter::for_renderer(&r_red, FORMAT);
    ui_presenter.set_backdrop(&r_red, &regions, Default::default(), false);
    ui_presenter.adopt_held(Some(held_red));
    pollster::block_on(ui_presenter.prepare(&r_red)).unwrap();
    let ui_surf = texture(&r_red, size);
    let ui_view = ui_surf.create_view(&Default::default());
    let fallbacks = [
        (panel_region, [0.26, 0.26, 0.26, 1.0]),
        (sw_region, [0.26, 0.26, 0.26, 1.0]),
    ];

    for (pass, expected_frames, expected_rails) in [(0, [1, 0], [1, 0]), (1, [1, 1], [1, 1])] {
        let mut encoder = r_red.device().create_command_encoder(&Default::default());
        ui_presenter.encode_ui(&r_red, &mut encoder, &ui_view, identity_view, true, &fallbacks).unwrap();
        r_red.submit_commands([encoder.finish()]);
        assert_eq!(ui_presenter.backdrop_frames(), expected_frames, "held pass {pass} base backdrop frames");
        assert_eq!(ui_presenter.sharp_rail_frames(), expected_rails, "held pass {pass} sharp rail frames");
    }
    let held_px = crate::layer_tests::page_bytes(&r_red, &ui_surf);
    let held_panel = sample_rgb_box(&held_px, size[0], [160, 24, 60, 24]);
    let held_sw_left = sample_rgb_box(&held_px, size[0], [54, 16, 16, 12]);
    let held_sw_right = sample_rgb_box(&held_px, size[0], [180, 16, 16, 12]);
    let held_rail = sample_rgb_box(&held_px, size[0], [166, 86, 12, 20]);
    assert!(
        max_rgb_delta(held_panel, ref_panel) <= 3.0 && held_panel[0] > held_panel[2] + 30.0,
        "held-only UI base panel glass must match blurred red paper instead of flat fallback: held={held_panel:.1?} ref={ref_panel:.1?}"
    );
    assert!(
        max_rgb_delta(held_sw_left, ref_sw_left) <= 3.0 && max_rgb_delta(held_sw_right, ref_sw_right) <= 3.0,
        "held-only UI surround-only glass must preserve outgoing paper geometry: left held={held_sw_left:.1?} ref={ref_sw_left:.1?}; right held={held_sw_right:.1?} ref={ref_sw_right:.1?}"
    );
    assert!(
        max_rgb_delta(held_rail, ref_rail) <= 5.0 && held_rail[0] > held_rail[2] + 40.0,
        "held-only UI sharp rail must refract red held canvas: held={held_rail:.1?} ref={ref_rail:.1?}"
    );

    let (r_shared, h_red, h_blue) = {
        let mut d = paint_document(size, "red-same-dev");
        set_source(&mut d, layer_core::color::source::rgba8_source(size, |_, _| [220, 36, 36, 255]));
        let mut r = WgpuRasterizer::new_native_headless(d.composition().color).unwrap();
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(d.scene(), size));
        let mut p = ViewportPresenter::for_renderer(&r, FORMAT);
        p.set_backdrop(&r, &regions, Default::default(), false);
        pollster::block_on(p.prepare(&r)).unwrap();
        let s = texture(&r, size);
        let sv = s.create_view(&Default::default());
        p.present(&r, &sv, half_view, dark_surround).unwrap();
        let h1 = p.capture_held(r.device(), r.queue()).unwrap();
        let mut d2 = paint_document(size, "blue-same-dev");
        set_source(&mut d2, layer_core::color::source::rgba8_source(size, |_, _| [36, 60, 220, 255]));
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(d2.scene(), size));
        p.present(&r, &sv, half_view, dark_surround).unwrap();
        let h2 = p.capture_held(r.device(), r.queue()).unwrap();
        let mut d3 = paint_document(size, "green-same-dev");
        set_source(&mut d3, layer_core::color::source::rgba8_source(size, |_, _| [36, 200, 60, 255]));
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(d3.scene(), size));
        (r, h1, h2)
    };
    let mut switched = ViewportPresenter::for_renderer(&r_shared, FORMAT);
    switched.set_backdrop(&r_shared, &regions, Default::default(), false);
    switched.adopt_held(Some(h_red));
    pollster::block_on(switched.prepare(&r_shared)).unwrap();
    let sw_surf = texture(&r_shared, size);
    let sw_view = sw_surf.create_view(&Default::default());
    let mut encoder = r_shared.device().create_command_encoder(&Default::default());
    switched.encode_ui(&r_shared, &mut encoder, &sw_view, identity_view, true, &fallbacks).unwrap();
    r_shared.submit_commands([encoder.finish()]);
    assert_eq!(switched.backdrop_frames(), [1, 0]);
    let px1 = sample_rgb_box(&crate::layer_tests::page_bytes(&r_shared, &sw_surf), size[0], [160, 24, 60, 24]);
    assert!(px1[0] > px1[2] + 30.0, "first held must blur red: {px1:.1?}");

    switched.adopt_held(Some(h_blue));
    let mut encoder = r_shared.device().create_command_encoder(&Default::default());
    switched.encode_ui(&r_shared, &mut encoder, &sw_view, identity_view, true, &fallbacks).unwrap();
    r_shared.submit_commands([encoder.finish()]);
    assert_eq!(switched.backdrop_frames(), [2, 0], "adopting new held must invalidate cached base blur");
    let px2 = sample_rgb_box(&crate::layer_tests::page_bytes(&r_shared, &sw_surf), size[0], [160, 24, 60, 24]);
    assert!(px2[2] > px2[0] + 30.0, "second held must blur blue: {px2:.1?}");

    switched.present(&r_shared, &sw_view, half_view, dark_surround).unwrap();
    assert_eq!(switched.backdrop_frames(), [3, 0], "switching from held to live artwork must invalidate cached base blur");
    let px3 = sample_rgb_box(&crate::layer_tests::page_bytes(&r_shared, &sw_surf), size[0], [160, 24, 60, 24]);
    assert!(px3[1] > px3[0] + 25.0 && px3[1] > px3[2] + 25.0, "live artwork must blur green: {px3:.1?}");
}

#[test]
fn encode_ui_on_bucketed_surface_preserves_edges_crossfade_rails_elevated_and_held_navigator() {
    use crate::layer_tests::placement::{paint_document, set_source};

    let logical = [256u32, 192];
    let bucketed = [384u32, 256];
    let doc_size = [384u32, 320];
    let mut doc = paint_document(doc_size, "bucketed-held-glass");
    set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(doc_size, |x, _| {
            if x < doc_size[0] / 2 {
                [36, 90, 220, 255]
            } else {
                [220, 36, 36, 255]
            }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc.scene(), doc_size));

    let dark_surround = [0.025, 0.025, 0.025, 1.0];
    let panel_rule = [0.985383, -0.32, 0.32, 0.0];
    let panel_options = [0.6, 2., 0.85, 0.];
    let nav_panel = region([168., 8., 76., 32.], [6.; 4]).with_contrast(panel_rule, panel_options);
    let slim_header = region([168., 44., 76., 22.], [8.; 4]).with_contrast(panel_rule, panel_options);
    let panel_body = region([168., 70., 76., 104.], [10.; 4]).with_contrast(panel_rule, panel_options);
    let slim_toolbar = region([246., 70., 8., 104.], [4.; 4]).with_contrast(panel_rule, panel_options);
    let left_rail = BackdropRegion::rail([16., 70., 20., 80.], 26., [76., 144.], 110., 1., 1., false);
    let base_regions = [nav_panel, slim_header, panel_body, slim_toolbar, left_rail];
    let elevated_popover = region([140., 96., 44., 22.], [8.; 4]).with_contrast(panel_rule, panel_options);
    let nav_overview = crate::OverviewPlacement {
        bounds: [176., 14., 60., 20.],
        clip: None,
        work_area: [[176., 14.], [236., 14.], [236., 34.], [176., 34.]],
        outline_linear: [0.; 3],
        scale: 1.,
        opacity: 1.,
    };
    let canvas_view = ViewState {
        width_px: logical[0],
        height_px: logical[1],
        document_to_surface: [1., 0., 0., 1., -64., -64.],
    };

    let ref_surf = texture(&r, bucketed);
    let ref_view = ref_surf.create_view(&Default::default());
    let mut ref_presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    ref_presenter.set_backdrop(&r, &base_regions, Default::default(), false);
    ref_presenter.set_elevated_backdrop(&r, &[vec![elevated_popover]], Default::default(), false);
    ref_presenter.set_overviews(&r, &[nav_overview]);
    pollster::block_on(ref_presenter.prepare(&r)).unwrap();
    ref_presenter.present(&r, &ref_view, canvas_view, dark_surround).unwrap();
    let ref_px = crate::layer_tests::page_bytes(&r, &ref_surf);
    let held = ref_presenter.capture_held(r.device(), r.queue()).expect("captured held canvas and navigator");
    assert!(held.navigator.is_some());

    let mut ui_presenter = ViewportPresenter::for_renderer(&r, FORMAT);
    ui_presenter.set_backdrop(&r, &base_regions, Default::default(), false);
    ui_presenter.set_elevated_backdrop(&r, &[vec![elevated_popover]], Default::default(), false);
    ui_presenter.adopt_held(Some(held));
    pollster::block_on(ui_presenter.prepare(&r)).unwrap();
    let ui_surf = texture(&r, bucketed);
    let ui_view = ui_surf.create_view(&Default::default());

    let mut encoder = r.device().create_command_encoder(&Default::default());
    ui_presenter.encode_ui(&r, &mut encoder, &ui_view, canvas_view, true, &[]).unwrap();
    r.submit_commands([encoder.finish()]);
    let frame1_px = crate::layer_tests::page_bytes(&r, &ui_surf);

    let checks = [
        ("slim header (100% edges)", [180, 50, 52, 10]),
        ("panel body top-left corner", [170, 74, 6, 6]),
        ("panel body 2px left edge", [169, 100, 2, 40]),
        ("panel body interior", [192, 110, 32, 32]),
        ("slim right toolbar", [248, 90, 4, 50]),
        ("left sharp rail", [20, 90, 12, 40]),
        ("elevated popover", [148, 102, 28, 10]),
    ];
    for (label, rect) in checks {
        let got = sample_rgb_box(&frame1_px, bucketed[0], rect);
        let want = sample_rgb_box(&ref_px, bucketed[0], rect);
        assert!(
            max_rgb_delta(got, want) <= 3.0,
            "frame 1 {label} must match settled glass on bucketed target: got={got:.1?} want={want:.1?}"
        );
        if label != "left sharp rail" {
            assert!(
                got[0] < 150.0,
                "frame 1 {label} must not leak sharp red held artwork: got={got:.1?}"
            );
        }
    }
    let nav_left = sample_rgb_box(&frame1_px, bucketed[0], [180, 18, 20, 12]);
    let nav_want = sample_rgb_box(&ref_px, bucketed[0], [180, 18, 20, 12]);
    assert!(
        max_rgb_delta(nav_left, nav_want) <= 3.0 && nav_left[2] > nav_left[0] + 100.0,
        "frame 1 held navigator must stay visible above navigator panel glass: got={nav_left:.1?} want={nav_want:.1?}"
    );

    let mut outgoing_body = panel_body;
    outgoing_body.shape[1] = 0.55;
    let mut incoming_body = panel_body;
    incoming_body.shape[1] = 0.45;
    let crossfade_regions = [nav_panel, slim_header, outgoing_body, incoming_body, slim_toolbar, left_rail];
    ref_presenter.set_backdrop(&r, &crossfade_regions, Default::default(), false);
    ref_presenter.present(&r, &ref_view, canvas_view, dark_surround).unwrap();
    let ref_frame2_px = crate::layer_tests::page_bytes(&r, &ref_surf);

    ui_presenter.set_backdrop(&r, &crossfade_regions, Default::default(), false);
    let mut encoder = r.device().create_command_encoder(&Default::default());
    ui_presenter.encode_ui(&r, &mut encoder, &ui_view, canvas_view, true, &[]).unwrap();
    r.submit_commands([encoder.finish()]);
    let frame2_px = crate::layer_tests::page_bytes(&r, &ui_surf);

    for (label, rect) in [
        ("crossfade panel top strip", [180, 76, 48, 16]),
        ("crossfade panel left strip", [174, 96, 20, 50]),
        ("crossfade slim header", [180, 50, 52, 10]),
        ("crossfade slim right toolbar", [248, 90, 4, 50]),
    ] {
        let got = sample_rgb_box(&frame2_px, bucketed[0], rect);
        let want = sample_rgb_box(&ref_frame2_px, bucketed[0], rect);
        assert!(
            max_rgb_delta(got, want) <= 3.0 && got[0] < 185.0,
            "frame 2 {label} must match settled crossfade glass on bucketed target: got={got:.1?} want={want:.1?}"
        );
    }
    let nav_left_2 = sample_rgb_box(&frame2_px, bucketed[0], [180, 18, 20, 12]);
    assert!(
        max_rgb_delta(nav_left_2, nav_want) <= 3.0 && nav_left_2[2] > nav_left_2[0] + 100.0,
        "frame 2 held navigator must stay visible above navigator panel glass: got={nav_left_2:.1?} want={nav_want:.1?}"
    );
}

#[test]
fn tab_switch_crossfade_transitions_surround_step_paper_coverage_across_sizes_and_rotations() {
    use crate::layer_tests::placement::{paint_document, set_source};
    use std::sync::atomic::{AtomicU64, Ordering};

    let size = [256u32, 256];
    let dark_surround = [0.025, 0.025, 0.025, 1.0];
    let doc_a_size = [112u32, 256];
    let doc_b_size = [256u32, 112];
    let view_a = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let view_b = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., 144.] };

    let mut doc_a = paint_document(doc_a_size, "portrait-red");
    set_source(&mut doc_a, layer_core::color::source::rgba8_source(doc_a_size, |_, _| [220, 48, 48, 255]));
    let mut doc_b = paint_document(doc_b_size, "landscape-blue");
    set_source(&mut doc_b, layer_core::color::source::rgba8_source(doc_b_size, |_, _| [48, 72, 220, 255]));

    let switcher_top = BackdropRegion::rounded([16., 16., 224., 64.], [8.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast([0.985383, -0.32, 0.32, 0.0], [0.6, 3., 0., 0.]);
    let switcher_bottom = BackdropRegion::rounded([16., 176., 224., 64.], [8.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast([0.985383, -0.32, 0.32, 0.0], [0.6, 3., 0., 0.]);
    let regions = [switcher_top, switcher_bottom];

    let sample_logical = |bytes: &[u8], turns: u32, [lx, ly, lw, lh]: [u32; 4]| -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut count = 0.0f32;
        for y in ly..ly + lh {
            for x in lx..lx + lw {
                let (px, py) = match turns % 4 {
                    1 => (size[1] - 1 - y, x),
                    2 => (size[0] - 1 - x, size[1] - 1 - y),
                    3 => (y, size[0] - 1 - x),
                    _ => (x, y),
                };
                let idx = ((py * size[0] + px) * 4) as usize;
                for c in 0..3 {
                    sum[c] += bytes[idx + c] as f32;
                }
                count += 1.0;
            }
        }
        sum.map(|v| v / count)
    };

    for turns in [0u32, 1] {
        for hold in [false, true] {
            let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
            let clock = now.clone();
            let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
            r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

            crate::test_support::submit_settled(&mut r, FramePacket { view: view_a, ..crate::test_support::packet(doc_a.scene(), doc_a_size) });
            let mut ref_a = ViewportPresenter::for_renderer(&r, FORMAT);
            ref_a.set_surface_rotation(turns);
            ref_a.set_backdrop(&r, &regions, Default::default(), hold);
            pollster::block_on(ref_a.prepare(&r)).unwrap();
            let surf_a = texture(&r, size);
            let view_surf_a = surf_a.create_view(&Default::default());
            ref_a.present(&r, &view_surf_a, view_a, dark_surround).unwrap();
            let bytes_a = crate::layer_tests::page_bytes(&r, &surf_a);
            let held_a = ref_a.capture_held(r.device(), r.queue()).unwrap().with_crossfade_distinct(true);

            crate::test_support::submit_settled(&mut r, FramePacket { view: view_b, ..crate::test_support::packet(doc_b.scene(), doc_b_size) });
            let mut ref_b = ViewportPresenter::for_renderer(&r, FORMAT);
            ref_b.set_surface_rotation(turns);
            ref_b.set_backdrop(&r, &regions, Default::default(), hold);
            pollster::block_on(ref_b.prepare(&r)).unwrap();
            let surf_b = texture(&r, size);
            let view_surf_b = surf_b.create_view(&Default::default());
            ref_b.present(&r, &view_surf_b, view_b, dark_surround).unwrap();
            let bytes_b = crate::layer_tests::page_bytes(&r, &surf_b);

            let mut fade_p = ViewportPresenter::for_renderer(&r, FORMAT);
            fade_p.set_surface_rotation(turns);
            fade_p.set_backdrop(&r, &regions, Default::default(), hold);
            fade_p.adopt_held(Some(held_a));
            pollster::block_on(fade_p.prepare(&r)).unwrap();
            let surf_f = texture(&r, size);
            let view_surf_f = surf_f.create_view(&Default::default());

            fade_p.present(&r, &view_surf_f, view_b, dark_surround).unwrap();
            let bytes_t0 = crate::layer_tests::page_bytes(&r, &surf_f);

            now.store(1_050_000_000, Ordering::Release);
            fade_p.present(&r, &view_surf_f, view_b, dark_surround).unwrap();
            let bytes_mid = crate::layer_tests::page_bytes(&r, &surf_f);

            now.store(1_150_000_000, Ordering::Release);
            fade_p.present(&r, &view_surf_f, view_b, dark_surround).unwrap();
            let bytes_end = crate::layer_tests::page_bytes(&r, &surf_f);

            for (label, box_rect) in [
                ("a-only-paper (top-left)", [28, 32, 40, 32]),
                ("b-only-paper (bottom-right)", [160, 192, 48, 32]),
                ("surround-only (top-right)", [160, 32, 48, 32]),
            ] {
                let pa = sample_logical(&bytes_a, turns, box_rect);
                let pb = sample_logical(&bytes_b, turns, box_rect);
                let p0 = sample_logical(&bytes_t0, turns, box_rect);
                let pm = sample_logical(&bytes_mid, turns, box_rect);
                let pe = sample_logical(&bytes_end, turns, box_rect);
                for c in 0..3 {
                    assert!(
                        (p0[c] - pa[c]).abs() <= 2.5,
                        "turns={turns} hold={hold} {label} t=0 must use A paper mask on live route: t0={p0:.1?} ref_a={pa:.1?}"
                    );
                    assert!(
                        (pe[c] - pb[c]).abs() <= 2.5,
                        "turns={turns} hold={hold} {label} t=150ms must match pure B paper mask: end={pe:.1?} ref_b={pb:.1?}"
                    );
                }
                if label != "surround-only (top-right)" {
                    let dist_a_b: f32 = (0..3).map(|c| (pa[c] - pb[c]).abs()).sum();
                    let dist_m_a: f32 = (0..3).map(|c| (pm[c] - pa[c]).abs()).sum();
                    let dist_m_b: f32 = (0..3).map(|c| (pm[c] - pb[c]).abs()).sum();
                    assert!(
                        dist_a_b > 40.0 && dist_m_a > 10.0 && dist_m_b > 10.0,
                        "turns={turns} hold={hold} {label} mid-fade must transition paper coverage smoothly: a={pa:.1?} mid={pm:.1?} b={pb:.1?}"
                    );
                }
            }
        }
    }
}

#[test]
fn tab_switch_retarget_a_to_b_to_c_preserves_committed_surround_step_coverage() {
    use crate::layer_tests::placement::{paint_document, set_source};
    use std::sync::atomic::{AtomicU64, Ordering};

    let size = [256u32, 256];
    let decode = |c: u8| layer_core::color::srgb_decode(c as f32 / 255.);
    let light_surround = [decode(184), decode(184), decode(184), 1.0];
    let doc_a_size = [112u32, 256];
    let doc_bc_size = [256u32, 112];
    let view_a = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., 0.] };
    let view_bc = ViewState { width_px: size[0], height_px: size[1], document_to_surface: [1., 0., 0., 1., 0., 144.] };

    let mut doc_a = paint_document(doc_a_size, "retarget-portrait-a");
    set_source(&mut doc_a, layer_core::color::source::rgba8_source(doc_a_size, |_, _| [184, 184, 184, 255]));
    let mut doc_b = paint_document(doc_bc_size, "retarget-landscape-b");
    set_source(&mut doc_b, layer_core::color::source::rgba8_source(doc_bc_size, |_, _| [48, 72, 220, 255]));
    let mut doc_c = paint_document(doc_bc_size, "retarget-landscape-c");
    set_source(&mut doc_c, layer_core::color::source::rgba8_source(doc_bc_size, |_, _| [48, 200, 72, 255]));

    let switcher_top = BackdropRegion::rounded([16., 16., 224., 64.], [8.; 4], BackdropRegion::SQUIRCLE)
        .with_contrast([0.302748, 0.32, 0.32, -0.0812], [0.6, 3., 0., 0.]);
    let regions = [switcher_top];
    let a_only_box = [28u32, 32, 40, 24];

    for hold in [false, true] {
        let now = std::sync::Arc::new(AtomicU64::new(1_000_000_000));
        let clock = now.clone();
        let mut r = WgpuRasterizer::new_native_headless(doc_a.composition().color).unwrap();
        r.set_runtime_clock(std::sync::Arc::new(move || clock.load(Ordering::Acquire)));

        crate::test_support::submit_settled(&mut r, FramePacket { view: view_a, ..crate::test_support::packet(doc_a.scene(), doc_a_size) });
        let mut ref_a = ViewportPresenter::for_renderer(&r, FORMAT);
        ref_a.set_backdrop(&r, &regions, Default::default(), hold);
        pollster::block_on(ref_a.prepare(&r)).unwrap();
        let surf_a = texture(&r, size);
        ref_a.present(&r, &surf_a.create_view(&Default::default()), view_a, light_surround).unwrap();
        let held_a = ref_a.capture_held(r.device(), r.queue()).unwrap().with_crossfade_distinct(true);

        crate::test_support::submit_settled(&mut r, FramePacket { view: view_bc, ..crate::test_support::packet(doc_b.scene(), doc_bc_size) });
        let mut p_b = ViewportPresenter::for_renderer(&r, FORMAT);
        p_b.set_backdrop(&r, &regions, Default::default(), hold);
        p_b.adopt_held(Some(held_a));
        pollster::block_on(p_b.prepare(&r)).unwrap();
        let surf_b = texture(&r, size);
        let view_surf_b = surf_b.create_view(&Default::default());
        p_b.present(&r, &view_surf_b, view_bc, light_surround).unwrap();
        now.store(1_050_000_000, Ordering::Release);
        p_b.present(&r, &view_surf_b, view_bc, light_surround).unwrap();
        let mid_ab = sample_rgb_box(&crate::layer_tests::page_bytes(&r, &surf_b), size[0], a_only_box);
        let held_ab = p_b.capture_held(r.device(), r.queue()).unwrap().with_crossfade_distinct(true);

        crate::test_support::submit_settled(&mut r, FramePacket { view: view_bc, ..crate::test_support::packet(doc_c.scene(), doc_bc_size) });
        let mut ref_c = ViewportPresenter::for_renderer(&r, FORMAT);
        ref_c.set_backdrop(&r, &regions, Default::default(), hold);
        pollster::block_on(ref_c.prepare(&r)).unwrap();
        let surf_ref_c = texture(&r, size);
        ref_c.present(&r, &surf_ref_c.create_view(&Default::default()), view_bc, light_surround).unwrap();
        let pure_c = sample_rgb_box(&crate::layer_tests::page_bytes(&r, &surf_ref_c), size[0], a_only_box);
        assert!(
            max_rgb_delta(mid_ab, pure_c) >= 4.0,
            "hold={hold}: mid A->B surround step must be visibly distinct from pure C: mid_ab={mid_ab:.1?} pure_c={pure_c:.1?}"
        );

        let mut p_c = ViewportPresenter::for_renderer(&r, FORMAT);
        p_c.set_backdrop(&r, &regions, Default::default(), hold);
        p_c.adopt_held(Some(held_ab));
        pollster::block_on(p_c.prepare(&r)).unwrap();
        let surf_c = texture(&r, size);
        let view_surf_c = surf_c.create_view(&Default::default());

        let mut ui_enc = r.device().create_command_encoder(&Default::default());
        p_c.encode_ui(&r, &mut ui_enc, &view_surf_c, view_bc, true, &[]).unwrap();
        r.submit_commands([ui_enc.finish()]);
        let ui_handoff = sample_rgb_box(&crate::layer_tests::page_bytes(&r, &surf_c), size[0], a_only_box);
        assert!(
            max_rgb_delta(ui_handoff, mid_ab) <= 1.5,
            "hold={hold}: held UI frame on A->B->C must preserve committed 19/27 surround weight: got={ui_handoff:.1?} want={mid_ab:.1?} pure_c={pure_c:.1?}"
        );

        p_c.present(&r, &view_surf_c, view_bc, light_surround).unwrap();
        let c_t0 = sample_rgb_box(&crate::layer_tests::page_bytes(&r, &surf_c), size[0], a_only_box);
        assert!(
            max_rgb_delta(c_t0, mid_ab) <= 1.5,
            "hold={hold}: A->B->C t=0 must not jump surround-step glass: got={c_t0:.1?} want={mid_ab:.1?} pure_c={pure_c:.1?}"
        );

        now.store(1_200_000_000, Ordering::Release);
        p_c.present(&r, &view_surf_c, view_bc, light_surround).unwrap();
        let c_end = sample_rgb_box(&crate::layer_tests::page_bytes(&r, &surf_c), size[0], a_only_box);
        assert!(
            max_rgb_delta(c_end, pure_c) <= 1.5,
            "hold={hold}: A->B->C end must match pure C: got={c_end:.1?} want={pure_c:.1?}"
        );
    }
}

#[test]
fn a_planned_blur_never_keeps_an_area_whose_canvas_changed() {
    let (extent, reach) = ([160u32, 160], 6);
    let mark = |outdated: &mut Vec<bool>, area: PixelRect, value: bool| for y in area.min_y()..area.max_y() {
        outdated[(y * extent[0] + area.min_x()) as usize..(y * extent[0] + area.max_x()) as usize].fill(value);
    };
    for seed in 1..400u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut next = |limit: u32| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; (state >> 33) as u32 % limit };
        let mut planner = BlurPlanner::new();
        let mut outdated = vec![true; (extent[0] * extent[1]) as usize];
        let mut glass = [PixelRect::new(10, 10, 60, 24), PixelRect::new(100, 20, 150, 140)];
        for step in 0..12 {
            if next(3) == 0 { let [x, y] = [next(100), next(130)]; glass[0] = PixelRect::new(x, y, x + 50, y + 14); }
            let hold = next(4) == 0;
            let damage: Vec<PixelRect> = (0..next(3)).map(|_| { let [x, y] = [next(120), next(120)]; PixelRect::new(x, y, x + 1 + next(39), y + 1 + next(39)) }).collect();
            for area in &damage { mark(&mut outdated, area.expand(reach, extent), true); }
            let plan = planner.plan(extent, reach, layer_core::Affine::IDENTITY, false, false, hold, false, false, (step != 0).then_some(&damage), &glass);
            for work in &plan.work { mark(&mut outdated, BlurPlanner::interior(extent, reach, *work), false); }
            for area in glass.iter().filter(|_| !hold) {
                assert!((area.min_y()..area.max_y()).all(|y| !outdated[(y * extent[0] + area.min_x()) as usize..(y * extent[0] + area.max_x()) as usize].contains(&true)),
                    "seed {seed} step {step}: {area:?} shows a blur of an earlier canvas");
            }
        }
    }
}

#[test]
fn a_planned_blur_lists_each_glass_area_once_while_the_canvas_keeps_changing() {
    let extent = [160u32, 160];
    let panel = PixelRect::new(20, 20, 140, 140);
    let glass = [panel, PixelRect::new(30, 30, 80, 44), panel];
    let mut planner = BlurPlanner::new();
    planner.plan(extent, 6, layer_core::Affine::IDENTITY, false, false, false, false, false, None, &glass);
    for frame in 0..12 {
        let plan = planner.plan(extent, 6, layer_core::Affine::IDENTITY, false, false, false, false, false, Some(&[PixelRect::full(extent)]), &glass);
        assert_eq!((plan.cached.len(), plan.fresh.len()), (glass.len(), 0), "frame {frame}");
        assert_eq!(planner.valid, [panel], "frame {frame}");
    }
}

#[test]
fn glass_keeps_its_straight_band_after_a_dropped_frame() {
    let size = [256, 128];
    let r = document(size);
    let surround = [200u8, 40, 30].map(|c| layer_core::color::srgb_decode(c as f32 / 255.));
    let surround = [surround[0], surround[1], surround[2], 1.];
    let base_pill = region([16., 16., 192., 48.], [24.; 4]).with_contrast(DARK, PROBED);
    let elevated_pill = region([16., 72., 192., 48.], [24.; 4]).with_contrast(LIGHT, PROBED);
    let mut failures = Vec::new();
    for (name, base, elevated) in [
        ("base glass", &[base_pill][..], &[][..]),
        ("elevated glass", &[][..], &[vec![elevated_pill]][..]),
        ("base and elevated glass", &[base_pill][..], &[vec![elevated_pill]][..]),
    ] {
        let configure = |presenter: &mut ViewportPresenter| {
            presenter.set_backdrop(&r, base, Default::default(), false);
            presenter.set_elevated_backdrop(&r, elevated, Default::default(), false);
        };
        let fresh_surface = texture(&r, size);
        let fresh_view = fresh_surface.create_view(&Default::default());
        let mut fresh = ViewportPresenter::for_renderer(&r, FORMAT);
        configure(&mut fresh);
        pollster::block_on(fresh.prepare(&r)).unwrap();
        fresh.present(&r, &fresh_view, view(size, 0.), surround).unwrap();
        let expected = crate::layer_tests::page_bytes(&r, &fresh_surface);

        let surface = texture(&r, size);
        let surface_view = surface.create_view(&Default::default());
        let mut presenter = ViewportPresenter::for_renderer(&r, FORMAT);
        configure(&mut presenter);
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &surface_view, view(size, 0.), surround).unwrap();

        let mut dropped = r.device().create_command_encoder(&Default::default());
        presenter.encode(&r, &mut dropped, &surface_view, view(size, 0.), surround).unwrap();
        drop(dropped);
        presenter.commit_present(false);

        presenter.present(&r, &surface_view, view(size, 0.), surround).unwrap();
        let recovered = crate::layer_tests::page_bytes(&r, &surface);
        if let Some((i, (got, want))) = recovered.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate()
            .find(|(_, (got, want))| got != want)
        {
            failures.push(format!(
                "{name}: pixel ({}, {}) got={got:?} want={want:?}",
                i as u32 % size[0],
                i as u32 / size[0],
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "frame after commit_present(false) differed from fresh presenter:\n{}",
        failures.join("\n"),
    );
}

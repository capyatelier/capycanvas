use std::os::fd::AsFd;
use std::sync::Mutex;

use ctk::TiledEdges;
use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_shm::{self, WlShm};
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_subcompositor::WlSubcompositor;
use wayland_client::protocol::wl_subsurface::WlSubsurface;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Dispatch, QueueHandle};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

pub(crate) const SHADOW_MARGIN: u32 = 20;
pub(crate) const RESIZE_REACH: f32 = 12.0;
const VIRTUAL_WINDOW: f32 = 1024.0;
const SLICES: usize = 8;

#[derive(Clone, Copy)]
struct Layer {
    blur: f32,
    spread: f32,
    alpha: f32,
}

const FOCUSED: &[Layer] = &[
    Layer { blur: 14.0, spread: 5.0, alpha: 0.15 },
    Layer { blur: 5.0, spread: 2.0, alpha: 0.10 },
    Layer { blur: 0.0, spread: 1.0, alpha: 0.05 },
];
const BACKDROP: &[Layer] = &[
    Layer { blur: 10.0, spread: 5.0, alpha: 0.08 },
    Layer { blur: 0.0, spread: 1.0, alpha: 0.05 },
];

fn erf(x: f32) -> f32 {
    let a = x.abs();
    let t = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * a * a) * a) * a;
    let t = t * t;
    x.signum() * (1.0 - 1.0 / (t * t))
}

fn gaussian(x: f32, sigma: f32) -> f32 {
    (-(x * x) / (2.0 * sigma * sigma)).exp() / ((2.0 * std::f32::consts::PI).sqrt() * sigma)
}

fn blurred_row(x: f32, y: f32, sigma: f32, corner: f32, half: [f32; 2]) -> f32 {
    let delta = (half[1] - corner - y.abs()).min(0.0);
    let curved = half[0] - corner + (corner * corner - delta * delta).max(0.0).sqrt();
    let scale = std::f32::consts::FRAC_1_SQRT_2 / sigma;
    0.5 * (erf((x + curved) * scale) - erf((x - curved) * scale))
}

fn rounded_coverage(p: [f32; 2], half: [f32; 2], corner: f32) -> f32 {
    let q = [p[0].abs() - half[0] + corner, p[1].abs() - half[1] + corner];
    let outside = q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - corner;
    (0.5 - outside).clamp(0.0, 1.0)
}

fn layer_alpha(layer: Layer, p: [f32; 2], window_half: [f32; 2], radius: u32) -> f32 {
    let half = window_half.map(|h| h + layer.spread);
    let corner = radius as f32 + layer.spread;
    if layer.blur <= 0.0 {
        return layer.alpha * rounded_coverage(p, half, corner);
    }
    let sigma = layer.blur * 0.5;
    let start = (-3.0 * sigma).clamp(p[1] - half[1], p[1] + half[1]);
    let end = (3.0 * sigma).clamp(p[1] - half[1], p[1] + half[1]);
    let step = (end - start) / 8.0;
    let covered: f32 = (0..8)
        .map(|i| {
            let y = start + step * (i as f32 + 0.5);
            blurred_row(p[0], p[1] - y, sigma, corner, half) * gaussian(y, sigma) * step
        })
        .sum();
    layer.alpha * covered
}

fn shadow_alpha(p: [f32; 2], layers: &[Layer], radius: u32) -> f32 {
    let half = [VIRTUAL_WINDOW * 0.5; 2];
    let centred = [p[0] - half[0], p[1] - half[1]];
    1.0 - layers.iter().map(|layer| 1.0 - layer_alpha(*layer, centred, half, radius)).product::<f32>()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShadowTile {
    pub(crate) size: [u32; 2],
    pub(crate) argb: Vec<u32>,
}

impl ShadowTile {
    fn render(origin: [f32; 2], logical: [u32; 2], scale: u32, layers: &[Layer], radius: u32) -> Self {
        let size = logical.map(|side| side * scale);
        let argb = (0..size[1])
            .flat_map(|y| (0..size[0]).map(move |x| [x, y]))
            .map(|[x, y]| {
                let p = [origin[0] + (x as f32 + 0.5) / scale as f32, origin[1] + (y as f32 + 0.5) / scale as f32];
                ((shadow_alpha(p, layers, radius) * 255.0).round() as u32) << 24
            })
            .collect();
        Self { size, argb }
    }

    fn mirrored(&self, x: bool, y: bool) -> Self {
        let [w, h] = self.size;
        let argb = (0..h)
            .flat_map(|row| (0..w).map(move |col| [col, row]))
            .map(|[col, row]| {
                let (sx, sy) = (if x { w - 1 - col } else { col }, if y { h - 1 - row } else { row });
                self.argb[(sy * w + sx) as usize]
            })
            .collect();
        Self { size: self.size, argb }
    }
}

pub(crate) fn shadow_tiles(scale: u32, focused: bool, radius: u32) -> [ShadowTile; SLICES] {
    let layers = if focused { FOCUSED } else { BACKDROP };
    let (margin, middle) = (SHADOW_MARGIN as f32, VIRTUAL_WINDOW * 0.5);
    let side = SHADOW_MARGIN + radius;
    let corner = ShadowTile::render([-margin, -margin], [side, side], scale, layers, radius);
    let top = ShadowTile::render([middle, -margin], [1, SHADOW_MARGIN], scale, layers, radius);
    let left = ShadowTile::render([-margin, middle], [SHADOW_MARGIN, 1], scale, layers, radius);
    [
        corner.mirrored(false, false),
        corner.mirrored(true, false),
        corner.mirrored(true, true),
        corner.mirrored(false, true),
        top.mirrored(false, false),
        left.mirrored(true, false),
        top.mirrored(false, true),
        left,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SliceRect {
    pub(crate) origin: [i32; 2],
    pub(crate) size: [i32; 2],
    pub(crate) input: [i32; 4],
}

fn all_slice_rects(window: [u32; 2], radius: u32, square: bool) -> [SliceRect; SLICES] {
    let (m, r, q) = (SHADOW_MARGIN as i32, if square { 0 } else { radius as i32 }, RESIZE_REACH as i32);
    let (w, h) = (window[0] as i32, window[1] as i32);
    let (side, reach) = (m + r, q + r);
    let (span_x, span_y) = ((w - 2 * r).max(1), (h - 2 * r).max(1));
    [
        SliceRect { origin: [-m, -m], size: [side, side], input: [m - q, m - q, reach, reach] },
        SliceRect { origin: [w - r, -m], size: [side, side], input: [0, m - q, reach, reach] },
        SliceRect { origin: [w - r, h - r], size: [side, side], input: [0, 0, reach, reach] },
        SliceRect { origin: [-m, h - r], size: [side, side], input: [m - q, 0, reach, reach] },
        SliceRect { origin: [r, -m], size: [span_x, m], input: [0, m - q, span_x, q] },
        SliceRect { origin: [w, r], size: [m, span_y], input: [0, 0, q, span_y] },
        SliceRect { origin: [r, h], size: [span_x, m], input: [0, 0, span_x, q] },
        SliceRect { origin: [-m, r], size: [m, span_y], input: [m - q, 0, q, span_y] },
    ]
}

pub(crate) fn slice_rects(window: [u32; 2], radius: u32, tiled: TiledEdges) -> [Option<SliceRect>; SLICES] {
    let rects = all_slice_rects(window, radius, tiled.any());
    let free = [
        !tiled.left && !tiled.top,
        !tiled.right && !tiled.top,
        !tiled.right && !tiled.bottom,
        !tiled.left && !tiled.bottom,
        !tiled.top,
        !tiled.right,
        !tiled.bottom,
        !tiled.left,
    ];
    std::array::from_fn(|index| free[index].then_some(rects[index]))
}


#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameSliceTag;

struct Slice {
    surface: WlSurface,
    subsurface: WlSubsurface,
    viewport: WpViewport,
}

struct Art {
    scale: u32,
    buffers: [[WlBuffer; SLICES]; 2],
    transparent: WlBuffer,
    _pool: WlShmPool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Look {
    visible: bool,
    focused: bool,
    tiled: TiledEdges,
    scale: u32,
}

pub(crate) struct FrameShadow<D> {
    radius: u32,
    compositor: WlCompositor,
    qh: QueueHandle<D>,
    slices: [Slice; SLICES],
    arts: Mutex<Vec<Art>>,
    want: Mutex<Look>,
    shown: Mutex<(Look, [u32; 2])>,
}

impl<D> FrameShadow<D>
where
    D: Dispatch<WlSurface, FrameSliceTag>
        + Dispatch<WlSubsurface, ()>
        + Dispatch<WpViewport, ()>
        + Dispatch<WlRegion, ()>
        + Dispatch<WlShmPool, ()>
        + Dispatch<WlBuffer, ()>
        + 'static,
{
    pub(crate) fn new(
        compositor: &WlCompositor, subcompositor: &WlSubcompositor, viewporter: &WpViewporter, parent: &WlSurface,
        qh: &QueueHandle<D>, radius: u32,
    ) -> Self {
        let slices = std::array::from_fn(|_| {
            let surface = compositor.create_surface(qh, FrameSliceTag);
            let subsurface = subcompositor.get_subsurface(&surface, parent, qh, ());
            subsurface.place_below(parent);
            let viewport = viewporter.get_viewport(&surface, qh, ());
            Slice { surface, subsurface, viewport }
        });
        Self {
            radius, compositor: compositor.clone(), qh: qh.clone(), slices,
            arts: Mutex::new(Vec::new()), want: Mutex::default(), shown: Mutex::default(),
        }
    }

    pub(crate) fn window_position(&self, slice: usize, local: [f32; 2]) -> [f32; 2] {
        let (look, window) = *self.shown.lock().unwrap();
        let origin = all_slice_rects(window, self.radius, look.tiled.any())[slice].origin;
        [origin[0] as f32 + local[0], origin[1] as f32 + local[1]]
    }

    pub(crate) fn slice_of(&self, surface: &WlSurface) -> Option<usize> {
        self.slices.iter().position(|slice| slice.surface == *surface)
    }

    pub(crate) fn prepare_scale(&self, shm: &WlShm, scale: f64) {
        let scale = scale.ceil().max(1.0) as u32;
        let mut arts = self.arts.lock().unwrap();
        if !arts.iter().any(|art| art.scale == scale)
            && let Some(art) = Art::new(shm, scale, self.radius, &self.qh)
        {
            arts.push(art);
        }
        self.want.lock().unwrap().scale = scale;
    }

    pub(crate) fn set_window_state(&self, visible: bool, focused: bool, tiled: TiledEdges) {
        let mut want = self.want.lock().unwrap();
        (want.visible, want.focused, want.tiled) = (visible, focused, tiled);
    }

    pub(crate) fn shown_window(&self) -> Option<[u32; 2]> {
        let (look, window) = *self.shown.lock().unwrap();
        look.visible.then_some(window)
    }

    pub(crate) fn apply(&self, window: [u32; 2]) {
        let want = *self.want.lock().unwrap();
        let arts = self.arts.lock().unwrap();
        let art = arts.iter().find(|art| art.scale == want.scale).filter(|_| want.visible);
        let look = Look { visible: art.is_some(), ..want };
        let mut shown = self.shown.lock().unwrap();
        if *shown == (look, window) {
            return;
        }
        let restyle = shown.0 != look;
        let tiled = look.tiled.any();
        for (index, (slice, rect)) in self.slices.iter().zip(slice_rects(window, self.radius, look.tiled)).enumerate() {
            match (art, rect) {
                (Some(art), Some(rect)) => {
                    slice.subsurface.set_position(rect.origin[0], rect.origin[1]);
                    slice.viewport.set_destination(rect.size[0], rect.size[1]);
                    let region = self.compositor.create_region(&self.qh, ());
                    region.add(rect.input[0], rect.input[1], rect.input[2], rect.input[3]);
                    slice.surface.set_input_region(Some(&region));
                    region.destroy();
                    if restyle {
                        let buffer = if tiled {
                            &art.transparent
                        } else {
                            &art.buffers[usize::from(!look.focused)][index]
                        };
                        slice.surface.attach(Some(buffer), 0, 0);
                        slice.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
                    }
                }
                _ if restyle => slice.surface.attach(None, 0, 0),
                _ => continue,
            }
            slice.surface.commit();
        }
        *shown = (look, window);
    }
}

impl Art {
    fn new<D: Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, ()> + 'static>(
        shm: &WlShm, scale: u32, radius: u32, qh: &QueueHandle<D>,
    ) -> Option<Self> {
        let looks = [shadow_tiles(scale, true, radius), shadow_tiles(scale, false, radius)];
        let mut bytes: Vec<u8> = looks.iter().flatten().flat_map(|tile| tile.argb.iter().flat_map(|px| px.to_ne_bytes())).collect();
        let transparent_offset = bytes.len() as i32;
        bytes.extend_from_slice(&0u32.to_ne_bytes());
        let file = crate::shell::create_shm_file(&bytes)?;
        let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
        let mut offset = 0;
        let buffers = looks.map(|tiles| {
            tiles.map(|tile| {
                let [w, h] = tile.size.map(|side| side as i32);
                let buffer = pool.create_buffer(offset, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
                offset += w * h * 4;
                buffer
            })
        });
        let transparent = pool.create_buffer(transparent_offset, 1, 1, 4, wl_shm::Format::Argb8888, qh, ());
        Some(Self { scale, buffers, transparent, _pool: pool })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(tile: &ShadowTile, logical: [f32; 2], scale: u32) -> f32 {
        let [x, y] = logical.map(|v| (v * scale as f32) as u32);
        (tile.argb[(y * tile.size[0] + x) as usize] >> 24) as f32 / 255.0
    }

    #[test]
    fn the_shadow_falls_off_like_libadwaita_and_fades_when_the_window_is_inactive() {
        for (scale, radius) in [(1, ctk::FLOATING_WINDOW_CORNER_RADIUS), (2, ctk::FLOATING_WINDOW_CORNER_RADIUS), (1, ctk::BREEZE_WINDOW_CORNER_RADIUS), (2, ctk::BREEZE_WINDOW_CORNER_RADIUS)] {
            let radius = radius as u32;
            let [focused, backdrop] = [true, false].map(|focused| shadow_tiles(scale, focused, radius));
            assert_eq!(focused[0].size, [(SHADOW_MARGIN + radius) * scale; 2], "the corner tile spans the margin and the window's corner");
            let top = |tiles: &[ShadowTile; SLICES], outside: f32| alpha(&tiles[4], [0.0, SHADOW_MARGIN as f32 - outside], scale);
            let near = top(&focused, 0.5);
            assert!((0.15..0.3).contains(&near), "scale {scale}: focused edge {near}");
            assert!(top(&backdrop, 0.5) < near, "scale {scale}: an inactive window casts a lighter shadow");
            for outside in [1.5, 4.5, 9.5] {
                assert!(top(&focused, outside + 1.0) < top(&focused, outside), "scale {scale}: fades with distance at {outside}");
            }
            assert!(top(&focused, SHADOW_MARGIN as f32 - 0.5) < 0.01, "scale {scale}: the margin holds the whole shadow");
            let corner = &focused[0];
            let inside_round = alpha(corner, [SHADOW_MARGIN as f32 + 0.5, SHADOW_MARGIN as f32 + 0.5], scale);
            assert!((0.02..near).contains(&inside_round), "scale {scale}: the shadow shows through the rounded corner: {inside_round}");
            assert!(alpha(corner, [0.0, 0.0], scale) < 0.01, "scale {scale}: the corner tile fades out at its far corner");
            assert_eq!(focused[1], focused[0].mirrored(true, false));
            assert_eq!(focused[6], focused[4].mirrored(false, true));
        }
    }

    #[test]
    fn slices_frame_the_window_and_take_input_only_within_reach_of_its_edges() {
        let window = [800, 600];
        let (m, r, q) = (SHADOW_MARGIN as i32, ctk::FLOATING_WINDOW_CORNER_RADIUS as i32, RESIZE_REACH as i32);
        let rects: Vec<_> = slice_rects(window, r as u32, TiledEdges::default()).into_iter().map(Option::unwrap).collect();
        let covers = |rect: &SliceRect, p: [i32; 2]| {
            let local = [p[0] - rect.origin[0], p[1] - rect.origin[1]];
            local[0] >= rect.input[0] && local[0] < rect.input[0] + rect.input[2]
                && local[1] >= rect.input[1] && local[1] < rect.input[1] + rect.input[3]
        };
        for p in [[-q, -q], [400, -1], [400, -q], [800, 300], [800 + q - 1, 599], [-1, 300], [400, 600 + q - 1], [799 + q, 600 + q - 1]] {
            assert_eq!(rects.iter().filter(|rect| covers(rect, p)).count(), 1, "{p:?} is in exactly one resize band");
        }
        for p in [[-q - 1, 300], [400, -q - 1], [800 + q, 300], [400, 600 + q], [-q - 1, -q - 1]] {
            assert!(!rects.iter().any(|rect| covers(rect, p)), "{p:?} passes through to the desktop");
        }
        let extent = rects.iter().fold([0, 0, 0, 0], |[x0, y0, x1, y1], rect| {
            [x0.min(rect.origin[0]), y0.min(rect.origin[1]), x1.max(rect.origin[0] + rect.size[0]), y1.max(rect.origin[1] + rect.size[1])]
        });
        assert_eq!(extent, [-m, -m, 800 + m, 600 + m]);
        assert_eq!(rects[4].size, [800 - 2 * r, m]);
    }

    #[test]
    fn snapped_slices_cover_only_free_edges_and_free_corners_at_full_length() {
        let window = [800, 600];
        let (m, r, q) = (SHADOW_MARGIN as i32, ctk::FLOATING_WINDOW_CORNER_RADIUS as u32, RESIZE_REACH as i32);
        let covers = |rect: &SliceRect, p: [i32; 2]| {
            let local = [p[0] - rect.origin[0], p[1] - rect.origin[1]];
            local[0] >= rect.input[0] && local[0] < rect.input[0] + rect.input[2]
                && local[1] >= rect.input[1] && local[1] < rect.input[1] + rect.input[3]
        };

        let half = TiledEdges { left: true, top: true, bottom: true, right: false };
        let half_rects = slice_rects(window, r, half);
        for (index, rect) in half_rects.iter().enumerate() {
            assert_eq!(rect.is_some(), index == 5, "half-left slice {index}");
        }
        assert_eq!(half_rects[5], Some(SliceRect { origin: [800, 0], size: [m, 600], input: [0, 0, q, 600] }));
        for p in [[800, 0], [800 + q - 1, 0], [800, 300], [800 + q - 1, 599]] {
            assert_eq!(half_rects.iter().flatten().filter(|rect| covers(rect, p)).count(), 1, "half-left free edge {p:?}");
        }
        for p in [[-1, 300], [400, -1], [400, 600], [800, -1], [800, 600], [800 + q, 300]] {
            assert_eq!(half_rects.iter().flatten().filter(|rect| covers(rect, p)).count(), 0, "half-left inactive {p:?}");
        }

        let quarter = TiledEdges { left: true, top: true, right: false, bottom: false };
        let quarter_rects = slice_rects(window, r, quarter);
        for (index, rect) in quarter_rects.iter().enumerate() {
            assert_eq!(rect.is_some(), matches!(index, 2 | 5 | 6), "top-left quarter slice {index}");
        }
        assert_eq!(quarter_rects[2], Some(SliceRect { origin: [800, 600], size: [m, m], input: [0, 0, q, q] }));
        assert_eq!(quarter_rects[5], Some(SliceRect { origin: [800, 0], size: [m, 600], input: [0, 0, q, 600] }));
        assert_eq!(quarter_rects[6], Some(SliceRect { origin: [0, 600], size: [800, m], input: [0, 0, 800, q] }));
        for p in [[800, 0], [800 + q - 1, 599], [0, 600], [799, 600 + q - 1], [800, 600], [800 + q - 1, 600 + q - 1]] {
            assert_eq!(quarter_rects.iter().flatten().filter(|rect| covers(rect, p)).count(), 1, "quarter free handle {p:?}");
        }
        for p in [[-1, 300], [400, -1], [-1, -1], [800, -1], [-1, 600], [800 + q, 300], [400, 600 + q], [800 + q, 600 + q]] {
            assert_eq!(quarter_rects.iter().flatten().filter(|rect| covers(rect, p)).count(), 0, "quarter inactive {p:?}");
        }
    }
}

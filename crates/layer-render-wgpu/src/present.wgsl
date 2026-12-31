struct Camera {
    inverse: vec4<f32>,
    offset_document: vec4<f32>,
    viewport: vec4<f32>,
    surround: vec4<f32>,
    selection: vec4<f32>,
    selection_inverse: vec4<f32>,
    rotation: vec4<f32>,
    overlay: vec4<f32>,
    crop: vec4<f32>,
    crop_offset: vec4<f32>,
    placed_x: vec4<f32>, placed_y: vec4<f32>, placed_extent: vec4<f32>,
    placed_options: vec4<f32>, placed_backdrop: vec4<f32>,
    composite: vec4<f32>,
    mapped: Resample,
    motion: vec4<f32>,
    motion_offset: vec4<f32>,
    split: vec4<f32>,
    split_size: vec4<f32>,
    split_region: vec4<f32>,
    motion_inverse: vec4<f32>,
    levels: vec4<f32>,
    fill_reveal: vec4<f32>,
    stand_in: vec4<f32>,
    strip_origin: vec4<f32>,
};
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var moved: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
struct Selection { rect: vec4<u32>, info: vec4<u32>, values: array<u32> }
@group(0) @binding(3) var<storage, read> selection: Selection;
@group(0) @binding(11) var saved_selection: texture_2d<u32>;
@group(0) @binding(4) var coarse: texture_2d<f32>;
struct DisplayCache { scale: f32, padding: u32, padding2: u32, written_pages: u32, window: vec4<u32>, written:array<u32> }
@group(0) @binding(5) var<storage, read> cache: DisplayCache;
@group(0) @binding(6) var kept: texture_2d<f32>;
@group(0) @binding(13) var navigator: texture_2d<f32>;
struct PaperShade { tile: vec4<f32>, light: vec4<f32>, paper: vec4<f32>, state: vec4<f32>, axes: vec4<f32>, slope: vec4<f32> };
@group(0) @binding(14) var<uniform> paper_shade: PaperShade;
@group(0) @binding(15) var paper_slope: texture_2d<f32>;
@group(0) @binding(16) var paper_sampler: sampler;
@group(0) @binding(17) var moving_paths: texture_2d<f32>;
@group(0) @binding(18) var above_paths: texture_2d<f32>;
@group(0) @binding(19) var moved_level: texture_2d<f32>;
@group(0) @binding(20) var kept_level: texture_2d<f32>;
@group(0) @binding(21) var fill_before: texture_2d<f32>;
@group(0) @binding(22) var coarse_level: texture_2d<f32>;
@group(0) @binding(23) var paint_map: texture_2d<u32>;
@group(0) @binding(24) var paint_pages: texture_2d<u32>;

// The backing buffer follows the display's native orientation. All artwork,
// cursor and UI geometry continues to use the host's logical viewport.
fn logical_surface(p: vec2<f32>) -> vec2<f32> {
    switch u32(camera.rotation.x) {
        case 1u: { return vec2(p.y, camera.viewport.y - p.x); }
        case 2u: { return camera.viewport.xy - p; }
        case 3u: { return vec2(camera.viewport.x - p.y, p.x); }
        default: { return p; }
    }
}
fn surface_clip(p: vec2<f32>) -> vec4<f32> {
    let clip = p / camera.viewport.xy * vec2(2., -2.) + vec2(-1., 1.);
    switch u32(camera.rotation.x) {
        case 1u: { return vec4(clip.y, -clip.x, 0., 1.); }
        case 2u: { return vec4(-clip, 0., 1.); }
        case 3u: { return vec4(-clip.y, clip.x, 0., 1.); }
        default: { return vec4(clip, 0., 1.); }
    }
}

// Coordinates of mip-cell centers. The final cell can represent less than a
// full footprint; preserve its actual position instead of stretching the image.
fn mip_coordinate(p: f32, extent: f32, scale: f32) -> f32 {
    let last = ceil(extent / scale) - 1.;
    if last <= 0. { return 0.; }
    let previous = (last - .5) * scale;
    if p > previous {
        let distance = .5 * (scale + extent - last * scale);
        return last - 1. + clamp((p - previous) / distance, 0., 1.);
    }
    return clamp(p / scale - .5, 0., last);
}
fn coarse_point(p: vec2<f32>) -> vec4<f32> {
    let extent = camera.offset_document.zw;
    let scale = camera.levels.y;
    let q = vec2(mip_coordinate(p.x, extent.x, scale), mip_coordinate(p.y, extent.y, scale)) - camera.stand_in.xy;
    let uv = (q + .5) / vec2<f32>(textureDimensions(coarse));
    if camera.stand_in.z != 0. { return textureSampleLevel(coarse_level, linear_sampler, uv, 0.); }
    return sample_float(coarse, linear_sampler, uv, 0.);
}
fn detail_point(p: vec2<f32>) -> vec4<f32> {
    let extent = camera.offset_document.zw;
    let scale = cache.scale;
    var q = vec2(mip_coordinate(p.x, extent.x, scale), mip_coordinate(p.y, extent.y, scale));
    if !grid_complete() {
        let cell=vec2<u32>(p/scale)/256u;
        let page=clamp(q,vec2<f32>(max(cell*256u,cache.window.xy)),vec2<f32>(min((cell+1u)*256u,cache.window.zw))-1.);
        let lo=floor(q)+.5;let hi=ceil(q)+.5;
        if any(q!=page) && (!grid_written(lo*scale) || !grid_written(hi*scale) || !grid_written(vec2(lo.x,hi.y)*scale) || !grid_written(vec2(hi.x,lo.y)*scale)) {
            q=page;
        }
    }
    if camera.stand_in.w > 1. && scale == 1. { q = square_pixels(q, camera.stand_in.w); }
    return level_sample(moved, moved_level, (q - vec2<f32>(cache.window.xy) + .5) / vec2<f32>(textureDimensions(moved)));
}
fn grid_complete()->bool {return cache.written_pages==((cache.window.z-cache.window.x+255u)/256u)*((cache.window.w-cache.window.y+255u)/256u);}
fn grid_written(p:vec2<f32>)->bool {
    if cache.scale<=0. {return false;}
    let point=vec2<u32>(p/cache.scale);
    if any(point<cache.window.xy) || any(point>=cache.window.zw) {return false;}
    if grid_complete() {return true;}
    let local=(point-cache.window.xy)/256u;
    let columns=(cache.window.z-cache.window.x+255u)/256u;
    let index=local.y*columns+local.x;
    return (cache.written[index/32u]&(1u<<(index%32u)))!=0u;
}
// Half-float display levels filter in hardware on every device.
fn level_sample(image: texture_2d<f32>, filtered: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    if camera.levels.x != 0. { return textureSampleLevel(filtered, linear_sampler, uv, 0.); }
    return sample_float(image, linear_sampler, uv, 0.);
}
fn placed_at(p:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>,linear:bool)->vec4<f32> {
    let span=abs(dx)+abs(dy);
    let low=max(p-span*.5,vec2(0.));
    let high=min(p+span*.5,camera.offset_document.zw);
    let fraction=(high-low)/max(span,vec2(1e-20));
    let h=vec3((low+high)*.5,1.);
    let center=vec2(dot(camera.placed_x.xyz,h),dot(camera.placed_y.xyz,h));
    let u=vec2(dot(camera.placed_x.xy,dx*fraction),dot(camera.placed_y.xy,dx*fraction))*.25;
    let v=vec2(dot(camera.placed_x.xy,dy*fraction),dot(camera.placed_y.xy,dy*fraction))*.25;
    let footprint=max(length(u),length(v));
    let extent=camera.placed_extent.xy;
    let outside=camera.placed_options.z;
    var color:vec4<f32>;
    if footprint<=1. {
        color=area_sample(moved,linear_sampler,extent,outside,center,u,v);
    } else if footprint<=camera.placed_extent.w {
        let ratio=camera.placed_extent.w;
        color=area_sample(kept,linear_sampler,extent/ratio,outside,center/ratio,u/ratio,v/ratio);
    } else {
        let ratio=camera.placed_extent.z;
        color=area_sample(coarse,linear_sampler,extent/ratio,outside,center/ratio,u/ratio,v/ratio);
    }
    return presentation_color(color,camera.placed_options.x,camera.placed_options.w,camera.placed_backdrop,linear);
}
fn presentation_color(color:vec4<f32>,opacity:f32,encode:f32,backdrop:vec4<f32>,linear:bool)->vec4<f32> {
    if linear && encode!=0. && (color.a*opacity==1. || backdrop.a==0.) {return color*opacity;}
    var layer=color;
    if encode!=0. && color.a>0. {layer=vec4(sdr_encode(color.rgb/color.a,CANVAS_SPACE)*color.a,color.a);}
    layer*=opacity;
    let result=layer+backdrop*(1.-layer.a);
    if linear {return canvas_linear(result);}
    return result;
}
fn mapped_at(p:vec2<f32>,dx:vec2<f32>,dy:vec2<f32>,linear:bool)->vec4<f32> {
    let span=abs(dx)+abs(dy);
    let low=max(p-span*.5,vec2(0.));
    let high=min(p+span*.5,camera.offset_document.zw);
    let fraction=(high-low)/max(span,vec2(1e-20));
    let color=mapped_color(8u,(low+high)*.5,dx*fraction,dy*fraction,false,false,vec2(0.),vec2(0.),vec2(0.));
    return presentation_color(color,camera.mapped.options.x,camera.mapped.encoding.x,camera.mapped.backdrop,linear);
}
fn paper_slope_shade(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> f32 {
    let size = paper_shade.tile.xy;
    let axes = mat2x2<f32>(paper_shade.axes.xy, paper_shade.axes.zw);
    let slope = textureSampleGrad(paper_slope, paper_sampler, axes * (p + paper_shade.tile.zw) / size, axes * dx / size, axes * dy / size).xy;
    return paper_shade_factor(mat2x2<f32>(paper_shade.slope.xy, paper_shade.slope.zw) * slope, paper_shade.light);
}
fn paper_relief(color: vec4<f32>, weight: f32, p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    if paper_shade.state.x == 0. || paper_shade.state.z != 0. { return color; }
    return paper_lit(color, paper_slope_shade(p, dx, dy), weight);
}
fn paper_backed(composite: vec4<f32>) -> vec4<f32> {
    return composite + paper_shade.paper * (1. - composite.a);
}
fn paper_composite(composite: vec4<f32>, p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let weight = select(1., 1. - composite.a * (1. - paper_shade.light.w), paper_shade.state.y != 0.);
    return paper_relief(canvas_linear(paper_backed(composite)), weight, p, dx, dy);
}
fn source_at(stand_in: bool, written: bool, p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let grid = grid_artwork_at(p, dx, dy, stand_in, written);
    if !stand_in || written { return moving_between(p, grid); }
    return grid;
}
fn artwork_at(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    if camera.placed_options.y==2. {return mapped_at(p,dx,dy,false);}
    if camera.placed_options.y!=0. { return placed_at(p,dx,dy,false); }
    return grid_artwork_at(p,dx,dy,camera.levels.y!=0.,grid_written(p));
}
fn moving_between(p: vec2<f32>, composite: vec4<f32>) -> vec4<f32> {
    if PLAIN || camera.split.w == 0. || any(p < camera.split_region.xy) || any(p >= camera.split_region.zw) { return composite; }
    let q = (camera.motion_inverse.xy * p.x + camera.motion_inverse.zw * p.y + camera.motion_offset.xy - camera.motion.xy) / camera.motion.z;
    let size = camera.motion_offset.zw;
    if any(q < vec2<f32>(-1.)) || any(q > size + 1.) { return composite; }
    let moving = sample_float(moving_paths, linear_sampler, q / size, 0.);
    if moving.a <= 0. { return composite; }
    let above = sample_float(above_paths, linear_sampler, (p - camera.split.xy) / camera.split.z / camera.split_size.xy, 0.);
    return above + moving * (1. - above.a) + (composite - above) * (1. - moving.a);
}
fn root_pair_cell(cell: vec2<f32>, root_size: vec2<f32>, scale: f32) -> vec4<f32> {
    let start = min(cell * 2., root_size - 1.);
    let window_end = min(camera.offset_document.zw, vec2<f32>(cache.window.zw) * scale);
    let doc_start = (start + vec2<f32>(cache.window.xy)) * scale;
    let footprint = min(vec2(scale * 2.), max(window_end - doc_start, vec2(scale)));
    let second = max(footprint - vec2(scale), vec2(0.));
    return level_sample(moved, moved_level, (start + second / footprint + .5) / root_size);
}
fn reduced_from_root(p: vec2<f32>, scale: f32) -> vec4<f32> {
    let extent = camera.offset_document.zw;
    let next_scale = scale * 2.;
    let root_size = vec2<f32>(textureDimensions(moved));
    let next_size = ceil(root_size * .5);
    let q = vec2(mip_coordinate(p.x, extent.x, next_scale), mip_coordinate(p.y, extent.y, next_scale));
    let local = clamp(q - vec2<f32>(cache.window.xy) * .5, vec2(0.), next_size - 1.);
    let lo = floor(local);
    let hi = min(lo + 1., next_size - 1.);
    let t = local - lo;
    let c00 = root_pair_cell(lo, root_size, scale);
    let c10 = root_pair_cell(vec2(hi.x, lo.y), root_size, scale);
    let c01 = root_pair_cell(vec2(lo.x, hi.y), root_size, scale);
    let c11 = root_pair_cell(hi, root_size, scale);
    return mix(mix(c00, c10, t.x), mix(c01, c11, t.x), t.y);
}
fn grid_artwork_at(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, stand_in: bool, written: bool) -> vec4<f32> {
    if !written {
        if stand_in {return restyled(coarse_point(p));}
        return vec4<f32>(0.);
    }
    if !grid_complete() {return detail_point(p);}
    let scale = cache.scale;
    let coarser = clamp(log2(max(length(dx), length(dy)) / scale) * 5. - 4., 0., 1.);
    if coarser == 0. { return detail_point(p); }
    let next_scale = camera.levels.w;
    var reduced: vec4<f32>;
    if next_scale > scale {
        let extent = camera.offset_document.zw;
        let q = vec2(mip_coordinate(p.x, extent.x, next_scale), mip_coordinate(p.y, extent.y, next_scale));
        let origin = vec2<f32>(cache.window.xy) * (scale / next_scale);
        reduced = level_sample(kept, kept_level, (q - origin + .5) / vec2<f32>(textureDimensions(kept)));
    } else {
        reduced = reduced_from_root(p, scale);
    }
    if coarser == 1. { return reduced; }
    return mix(detail_point(p), reduced, coarser);
}
fn restyled(c: vec4<f32>) -> vec4<f32> {
    let encoded = camera.levels.z != 0.;
    if encoded == (camera.composite.x != 0.) || c.a <= 0. { return c; }
    let rgb = c.rgb / c.a;
    return vec4<f32>(select(sdr_encode(rgb, CANVAS_SPACE), sdr_decode(rgb, CANVAS_SPACE), encoded) * c.a, c.a);
}
// Linear premultiplied artwork from the composite, which holds the
// document's encoded values when it blends perceptually (composite.x).
fn canvas_linear(c: vec4<f32>) -> vec4<f32> {
    if camera.composite.x == 0. || c.a <= 0. { return c; }
    return vec4<f32>(sdr_decode(c.rgb / c.a, CANVAS_SPACE) * c.a, c.a);
}

const PAINT_MAP_HEADER: u32 = 9u;
fn selection_is_being_painted() -> bool { return textureDimensions(paint_map).x >= PAINT_MAP_HEADER; }
fn selection_paint_at(p: vec2<u32>) -> i32 {
    let table = (vec2<u32>(camera.offset_document.zw) + 255u) >> vec2<u32>(8u);
    let page = p >> vec2<u32>(8u);
    if any(page >= table) || any(page >= textureDimensions(paint_map)) { return -1; }
    let slot = textureLoad(paint_map, vec2<i32>(page), 0).r;
    if slot == 0u { return -1; }
    let idx = slot - 1u;
    let cols = textureDimensions(paint_pages).x >> 6u;
    let tx = (idx % cols) * 64u + ((p.x & 255u) >> 2u);
    let ty = (idx / cols) * 256u + (p.y & 255u);
    let word = textureLoad(paint_pages, vec2<i32>(i32(tx), i32(ty)), 0).r;
    return i32((word >> ((p.x & 3u) * 8u)) & 255u);
}
fn paint_area_at(p: vec2<f32>, row0: i32, r: vec4<u32>, grid: vec2<u32>) -> f32 {
    let q = p - vec2<f32>(r.xy);
    if any(q < vec2<f32>(0.)) || any(q >= vec2<f32>(r.zw)) { return 0.; }
    let scale = vec2<f32>(grid) / vec2<f32>(r.zw);
    let f = q * scale - .5;
    let i = vec2<i32>(floor(f));
    let t = f - vec2<f32>(i);
    let hi = vec2<i32>(grid) - 1;
    let p0 = clamp(i, vec2<i32>(0), hi);
    let p1 = clamp(i + 1, vec2<i32>(0), hi);
    let v00 = bitcast<f32>(textureLoad(paint_map, vec2<i32>(p0.x, row0 + p0.y), 0).r);
    let v10 = bitcast<f32>(textureLoad(paint_map, vec2<i32>(p1.x, row0 + p0.y), 0).r);
    let v01 = bitcast<f32>(textureLoad(paint_map, vec2<i32>(p0.x, row0 + p1.y), 0).r);
    let v11 = bitcast<f32>(textureLoad(paint_map, vec2<i32>(p1.x, row0 + p1.y), 0).r);
    let g = mix(mix(v00, v10, t.x), mix(v01, v11, t.x), t.y);
    let grad = length(vec2<f32>(mix(v10 - v00, v11 - v01, t.y), mix(v01 - v00, v11 - v10, t.x)) * scale);
    return select(select(0., 1., g > 0.), clamp(.5 + g / grad, 0., 1.), grad > 1e-5);
}
fn selection_at(q: vec2<i32>) -> f32 {
    let size = selection.rect.zw;
    let uq = vec2<u32>(q);
    let inside = all(uq < size);
    let format = selection.info.y;
    var slot = 0u;
    if inside & (format >= 3u) { slot = selection.values[selection_table_index(size, uq)]; }
    let stored = inside & ((format < 3u) | (slot != 0u));
    let word = selection.values[select(0u, selection_word_index(size, format, uq, slot), stored)];
    return select(0., selection_decode_word(format, uq.x, slot, word), inside);
}
// Clipping resamples coverage placed with a scale or rotation bilinearly, so
// the outline does too; translated pixels keep their exact edges.
fn resampled_selection() -> bool {
    return any(camera.selection_inverse != vec4<f32>(1., 0., 0., 1.));
}
// Bilinear coverage at document point p and its document-space gradient.
fn selection_sample(p: vec2<f32>) -> vec3<f32> {
    let local = vec2<f32>(dot(camera.selection_inverse.xz, p), dot(camera.selection_inverse.yw, p)) + camera.selection.xy;
    let q = local - .5 - vec2<f32>(selection.rect.xy);
    let base = vec2<i32>(floor(q));
    let f = fract(q);
    let a = selection_at(base);
    let b = selection_at(base + vec2<i32>(1, 0));
    let c = selection_at(base + vec2<i32>(0, 1));
    let d = selection_at(base + vec2<i32>(1, 1));
    let cell = vec2<f32>(mix(b - a, d - c, f.y), mix(c - a, d - b, f.x));
    let gradient = vec2<f32>(dot(cell, camera.selection_inverse.xy), dot(cell, camera.selection_inverse.zw));
    return vec3<f32>(mix(mix(a, b, f.x), mix(c, d, f.x), f.y), gradient);
}
fn selection_coverage(p: vec2<f32>) -> f32 {
    if any(p < vec2<f32>(0.)) || any(p >= camera.offset_document.zw) { return 0.; }
    var base = 0.;
    if resampled_selection() {
        base = selection_sample(p).x;
    } else {
        let local = vec2<f32>(dot(camera.selection_inverse.xz, p), dot(camera.selection_inverse.yw, p)) + camera.selection.xy;
        base = selection_at(vec2<i32>(floor(local)) - vec2<i32>(selection.rect.xy));
    }
    base = select(base, 1. - base, camera.selection.w > .5);
    if !selection_is_being_painted() { return base; }
    let ip = vec2<u32>(floor(p));
    let painted = selection_paint_at(ip);
    var result = select(base, f32(painted) / 255., painted >= 0);
    let table = (vec2<u32>(camera.offset_document.zw) + 255u) >> vec2<u32>(8u);
    if textureDimensions(paint_map).y > table.y {
        let hy = i32(table.y);
        let rw = textureLoad(paint_map, vec2<i32>(2, hy), 0).r;
        let rh = textureLoad(paint_map, vec2<i32>(3, hy), 0).r;
        let vw = textureLoad(paint_map, vec2<i32>(4, hy), 0).r;
        let vh = textureLoad(paint_map, vec2<i32>(5, hy), 0).r;
        if rw > 0u && rh > 0u && vw > 0u && vh > 0u {
            let r = vec4<u32>(
                textureLoad(paint_map, vec2<i32>(0, hy), 0).r,
                textureLoad(paint_map, vec2<i32>(1, hy), 0).r,
                rw, rh,
            );
            let a = paint_area_at(vec2<f32>(ip) + .5, hy + 1, r, vec2<u32>(vw, vh));
            if a > 0. {
                let mode = textureLoad(paint_map, vec2<i32>(6, hy), 0).r;
                let opacity = bitcast<f32>(textureLoad(paint_map, vec2<i32>(7, hy), 0).r);
                let gray = bitcast<f32>(textureLoad(paint_map, vec2<i32>(8, hy), 0).r);
                var area_v = a;
                if mode == 2u { area_v = mix(base, gray, a * opacity); }
                if mode == 0u { area_v = base + (1. - base) * a * opacity; }
                if mode == 1u { area_v = base * (1. - a * opacity); }
                area_v = round(clamp(area_v, 0., 1.) * 255.) / 255.;
                if painted < 0 || abs(area_v - base) > abs(result - base) { result = area_v; }
            }
        }
    }
    return result;
}
fn selected(p: vec2<f32>) -> bool { return selection_coverage(p) >= .5; }
// The outline crosses a pixel where half coverage lies within dx or dy of p.
// Resampled coverage is linear enough within a pixel to find that crossing
// from one sample and its gradient, away from the document's edges.
fn outlined(p: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> bool {
    let reach = abs(dx) + abs(dy);
    if resampled_selection() && (!selection_is_being_painted() || selection_paint_at(vec2<u32>(floor(p))) < 0) && all(p - reach >= vec2<f32>(0.)) && all(p + reach < camera.offset_document.zw) {
        let sample = selection_sample(p);
        return abs(sample.x - .5) < max(abs(dot(sample.yz, dx)), abs(dot(sample.yz, dy)));
    }
    return selected(p-dx) != selected(p+dx) || selected(p-dy) != selected(p+dy);
}

// The crop tool's shield. `crop` maps document pixels onto the crop's unit
// square; `crop_offset.z` is the shield opacity and `.w` enables it.
fn inside_crop(p: vec2<f32>) -> bool {
    let q = vec2<f32>(dot(camera.crop.xz, p), dot(camera.crop.yw, p)) + camera.crop_offset.xy;
    return all(q >= vec2<f32>(0.)) && all(q <= vec2<f32>(1.));
}

struct Vertex { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) index: u32) -> Vertex {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vertex(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}
// Extended sRGB mirrors the transfer below zero. Preserve signed gamut
// coordinates and above-white values for the browser's color transform.
fn display_color(rgb: vec3<f32>) -> vec3<f32> {
    return sdr_encode(select(max(rgb, vec3(0.)), rgb, VIEW_EXTENDED_SRGB), 0u);
}
// Some attachment conversions truncate instead of rounding to nearest. Select
// the representable Float16 value explicitly; this is display-only quantization.
fn view_half(value:f32)->f32 {
    let magnitude=min(abs(value),65504.);
    if magnitude<0.00006103515625 {
        let scaled=magnitude*16777216.;let low=floor(scaled);let fraction=scaled-low;
        let rounded=low+select(0.,1.,fraction>.5 || (fraction==.5 && (u32(low)&1u)!=0u));
        return sign(value)*rounded/16777216.;
    }
    let bits=bitcast<u32>(magnitude);
    let rounded=(bits+4095u+((bits>>13u)&1u))&0xffffe000u;
    return sign(value)*bitcast<f32>(rounded);
}
fn view_store(original:vec4<f32>)->vec4<f32> {
    var c=vec4(original.rgb*VIEW_WHITE_SCALE,original.a);
    if VIEW_PQ {
        if original.a<=0. {return vec4(0.);}
        // PQ describes a bounded display derivative. The compositor maps this
        // BT.2020 signal to the monitor; extended editing samples stay intact.
        let rgb=view_bt2020(original.rgb/original.a);
        let p=pow(clamp(rgb*0.0203,vec3(0.),vec3(1.)),vec3(2610./16384.));
        let pq=pow((vec3(3424./4096.)+(2413./128.)*p)/(vec3(1.)+(2392./128.)*p),vec3(2523./32.));
        c=vec4(pq*original.a,original.a);
    }
    if VIEW_FLOAT16 {return vec4<f32>(view_half(c.r),view_half(c.g),view_half(c.b),view_half(c.a));}
    return c;
}
fn view_quantize(original:vec4<f32>,surface:vec2<f32>,enabled:bool)->vec4<f32> {
    let stored=view_store(original);
    if !VIEW_8BIT || !enabled || stored.a!=1. {return stored;}
    if VIEW_SRGB_ATTACHMENT {return vec4(dithered(sdr_encode(stored.rgb,0u),stored.rgb,surface),1.);}
    return vec4(dithered(stored.rgb,stored.rgb,surface),1.);
}
fn dithered(encoded:vec3<f32>,stored:vec3<f32>,surface:vec2<f32>)->vec3<f32> {
    let noise=quantization_noise(surface,0x3c6ef372u)/255.;
    let interior=vec3<bool>((encoded.r > 0. && encoded.r < 1.),(encoded.g > 0. && encoded.g < 1.),(encoded.b > 0. && encoded.b < 1.));
    let code=round(clamp(encoded+noise,vec3(0.),vec3(1.))*255.)/255.;
    if VIEW_SRGB_ATTACHMENT {return select(stored,srgb_code_decode(code),interior);}
    return select(stored,code,interior);
}
fn unmarked(shielded:bool)->bool {
    return (camera.composite.z==0.) & (camera.composite.w==0.) & (camera.selection.z<.5) & (camera.rotation.z<.5) & !shielded;
}
fn encoded_view(shielded:bool)->bool {
    return VIEW_8BIT & VIEW_SRGB & (CANVAS_SPACE==0u) & !PAPER & (camera.composite.x!=0.) & (hdr_view.rendition.w==0.) & (hdr_view.headroom.x<=1.)
        & !proofing() & !marking_screen() & unmarked(shielded);
}
@fragment fn fs_main(vertex: Vertex) -> @location(0) vec4<f32> {return surface_color(vertex);}
@fragment fn fs_surround(vertex: Vertex) -> @location(0) vec4<f32> {
    let surface = logical_surface(vertex.position.xy * camera.rotation.w + camera.strip_origin.xy - vec2<f32>(camera.viewport.w));
    return surround_color(vec2<f32>(dot(camera.inverse.xz, surface), dot(camera.inverse.yw, surface)) + camera.offset_document.xy);
}
fn surround_color(p: vec2<f32>) -> vec4<f32> {
    var rgb = view_ui_rgb(camera.surround.rgb);
    if !PLAIN && camera.crop_offset.w > .5 && inside_crop(p) {
        rgb = vec3<f32>(transparency_checker(p, 16.));
    }
    if camera.viewport.z > .5 { rgb = display_color(rgb); }
    return view_store(vec4<f32>(rgb, 1.));
}
fn surface_color(vertex:Vertex)->vec4<f32> {
    let stand_in = camera.levels.y != 0.;
    let footprint = camera.rotation.w;
    let phys = vertex.position.xy * footprint + camera.strip_origin.xy - vec2<f32>(camera.viewport.w);
    let surface = logical_surface(phys);
    if !PLAIN & (camera.fill_reveal.w!=0.) & (distance(surface,camera.fill_reveal.xy)>=camera.fill_reveal.z) {
        return textureLoad(fill_before,clamp(vec2<i32>(phys),vec2<i32>(0),vec2<i32>(textureDimensions(fill_before))-vec2<i32>(1)),0);
    }
    let p = vec2<f32>(dot(camera.inverse.xz, surface), dot(camera.inverse.yw, surface)) + camera.offset_document.xy;
    let extent = camera.offset_document.zw;
    let cropping = !PLAIN && camera.crop_offset.w > .5;
    let shielded = cropping && !inside_crop(p);
    let dx = camera.inverse.xy * footprint;
    let dy = camera.inverse.zw * footprint;
    var sample_p = p;
    var paper_cov = 1.;
    if footprint > 1. {
        let span = abs(dx) + abs(dy);
        let low = max(p - span * .5, vec2<f32>(0.));
        let high = min(p + span * .5, extent);
        let frac = clamp((high - low) / max(span, vec2<f32>(1e-20)), vec2<f32>(0.), vec2<f32>(1.));
        paper_cov = frac.x * frac.y;
        if paper_cov <= 0. { return surround_color(p); }
        sample_p = clamp((low + high) * .5, vec2<f32>(0.), max(extent - vec2<f32>(1e-3), vec2<f32>(0.)));
    } else if any(p < vec2<f32>(0.)) | any(p >= extent) {
        return surround_color(p);
    }
    let written = grid_written(sample_p);
    if !written & !stand_in {return surround_color(p);}
    // Explicit LOD keeps sampling valid across the finite-canvas boundary.
    let blended = source_at(stand_in, written, sample_p, dx, dy);
    if (paper_cov == 1.) & (blended.a == 1.) & encoded_view(shielded) {
        return vec4(dithered(blended.rgb, blended.rgb, surface), 1.);
    }
    var sampled = blended;
    if !PAPER || paper_shade.state.y == 0. { sampled = canvas_linear(blended); }
    var artwork = sampled;
    if PAPER && paper_shade.state.y != 0. { artwork = paper_composite(sampled, sample_p, dx, dy); }
    else if PAPER { artwork = paper_relief(sampled, 1., sample_p, dx, dy); }
    let paint = proof_artwork(artwork, sample_p);
    let checker = transparency_checker(sample_p, 16.);
    var rgb = screen_marked(paint, view_working_rgb(paint.rgb) + vec3<f32>(checker) * (1.0 - paint.a), checker);
    if PAPER && paper_shade.state.z != 0. { rgb = paper_lit(vec4<f32>(rgb, 1.), paper_slope_shade(sample_p, dx, dy), 1.).rgb; }
    if !PLAIN && (!stand_in || written) && (bitcast<u32>(artwork.a)&0x7fffffffu)!=0u {
        let bits=bitcast<vec3<u32>>(artwork.rgb);
        let shadows=camera.composite.z!=0. && (any((bits&vec3(0x7fffffffu))==vec3(0u)) || any((bits>>vec3(31u))!=vec3(0u)));
        let highlights=camera.composite.w!=0. && any(select(vec3(false), bits>=vec3(bitcast<u32>(artwork.a)), bits<vec3(0x80000000u)));
        let stripe=(u32(surface.x+surface.y)/4u)%2u==0u;
        if shadows && highlights {rgb=vec3(select(0.,1.,stripe));}
        else if shadows {rgb=select(vec3(0.02,0.05,0.5),vec3(0.12,0.3,1.),stripe);}
        else if highlights {rgb=select(vec3(0.5,0.02,0.02),vec3(1.,0.2,0.05),stripe);}
    }
    if camera.viewport.z > 0.5 {rgb = display_color(rgb);}
    // Raster-selection outlines are sampled at display resolution, never
    // traced/tessellated on the CPU or baked into the document composition.
    var tint = 0.;
    if !PLAIN && camera.rotation.z > .5 {
        let q=vec2<u32>(sample_p);
        let saved=unpack4x8unorm(textureLoad(saved_selection,vec2<i32>(q),0).r);
        if saved.a > 0. { rgb=mix(rgb,view_ui_rgb(saved.rgb/saved.a),saved.a); }
    }
    if !PLAIN && camera.selection.z > .5 && camera.rotation.y > .5 {
        let coverage = selection_coverage(sample_p);
        tint = max(tint,select(coverage,1.-coverage,camera.rotation.y > 1.5));
    }
    if !PLAIN { rgb = mix(rgb,view_ui_rgb(camera.overlay.rgb),clamp(tint*camera.overlay.a,0.,1.)); }
    if !PLAIN && camera.selection.z > .5 && camera.rotation.y < .5 {
        let dx = camera.inverse.xy * .6;
        let dy = camera.inverse.zw * .6;
        if outlined(sample_p, dx, dy) {
            rgb = vec3<f32>(select(0., 1., (surface.x+surface.y) % 6. < 3.));
        }
    }
    if shielded {
        let keep = 1. - camera.crop_offset.z;
        rgb = select(rgb * keep, sdr_encode(sdr_decode(rgb, 0u) * keep, 0u), camera.viewport.z > .5);
    }
    if paper_cov < 1. {
        return vec4(mix(surround_color(p).rgb, view_store(vec4<f32>(rgb, 1.)).rgb, paper_cov), 1.);
    }
    let quantize=paint.a>0. && unmarked(shielded);
    return view_quantize(vec4<f32>(rgb, 1.),surface,quantize);
}

struct CursorVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) line: vec4<f32>,
};
@group(1) @binding(0) var tool_cursor_distances: texture_2d_array<f32>;
fn tool_cursor_distance(icon: u32, point: vec2<i32>) -> f32 {
    let p = clamp(point, vec2(0), vec2(63));
    return (textureLoad(tool_cursor_distances, p, i32(icon), 0).r * 255. - 128.) / 16.;
}
const CURSOR_BAND: f32 = 4096.;
@vertex fn cursor_vertex(@builtin(vertex_index) vertex: u32,
    @location(0) start_point: vec2<f32>, @location(1) end_point: vec2<f32>,
    @location(2) offset: f32, @location(3) marker: f32, @location(4) scale: f32) -> CursorVertex {
    let corners = array<vec2<f32>, 6>(vec2<f32>(0.,-1.), vec2<f32>(1.,-1.), vec2<f32>(0.,1.), vec2<f32>(0.,1.), vec2<f32>(1.,-1.), vec2<f32>(1.,1.));
    if marker > 1.5 {
        let half = abs(end_point - start_point) * 0.5;
        let margin = select(0.5, 0.75 * scale + 0.5, marker > 3.5);
        let local = vec2<f32>(corners[vertex].x * 2. - 1., corners[vertex].y) * (half + margin);
        let point = (start_point + end_point) * 0.5 + local;
        return CursorVertex(surface_clip(point), local, vec4<f32>(half, marker, scale));
    }
    let extent = length(end_point-start_point);
    let along = (end_point-start_point) / max(extent, 0.0001);
    let corner = corners[vertex];
    let thickness = select(-marker, -marker - CURSOR_BAND, marker < -CURSOR_BAND);
    let local = vec2<f32>(corner.x * (extent + 4.0 * scale) - 2.0 * scale, corner.y * max(2.5, 1.5 + thickness) * scale);
    let point = start_point + along * local.x + vec2<f32>(-along.y, along.x) * local.y;
    return CursorVertex(surface_clip(point), local, vec4<f32>(extent, offset, marker, scale));
}
@fragment fn cursor_fragment(v: CursorVertex) -> @location(0) vec4<f32> {
    if v.line.z > 6.5 {
        let point = (v.local / v.line.w + vec2(10.)) * 3.2 - .5;
        let p = vec2<i32>(floor(point));
        let f = fract(point);
        let icon = u32(v.line.z - 7.);
        let d = mix(mix(tool_cursor_distance(icon, p), tool_cursor_distance(icon, p + vec2(1, 0)), f.x),
            mix(tool_cursor_distance(icon, p + vec2(0, 1)), tool_cursor_distance(icon, p + vec2(1, 1)), f.x), f.y) * v.line.w;
        let ink = clamp(.5 - d, 0., 1.);
        let halo = clamp(.75 * v.line.w + .5 - d, 0., 1.);
        return view_store(vec4(vec3(halo - ink), halo));
    }
    let distance = length(vec2<f32>(max(max(-v.local.x, v.local.x-v.line.x), 0.0), v.local.y));
    let scale = v.line.w;
    if v.line.z < 0. {
        let packed = vec4<u32>(u32(v.line.y)) >> vec4(18u, 12u, 6u, 0u);
        let color = vec4<f32>(packed & vec4(63u)) / 63.;
        if v.line.z < -CURSOR_BAND {
            let half = vec2(0.5 * v.line.x, 0.5 * (-v.line.z - CURSOR_BAND) * scale);
            let inside = clamp(half + 0.5 - abs(v.local - vec2(half.x, 0.)), vec2(0.), vec2(1.));
            let alpha = inside.x * inside.y * color.a;
            return view_store(vec4<f32>(color.rgb * alpha, alpha));
        }
        let core = clamp(-0.5 * v.line.z * scale + 0.5 - distance, 0., 1.) * color.a;
        let edge = clamp((0.75 - 0.5 * v.line.z) * scale + 0.5 - distance, 0., 1.) * color.a * 0.45 * (1. - core);
        return view_store(vec4<f32>(color.rgb * core + vec3(edge), core + edge));
    }
    var alpha = clamp(select(0.5, 1.5, v.line.z > 0.5) * scale + 0.5 - distance, 0.0, 1.0);
    var white = clamp(0.5 * scale + 0.5 - distance, 0.0, 1.0) * select(select(0.0, 1.0, ((v.local.x + v.line.y) / scale) % 6.0 < 3.0), 1.0, v.line.z > 0.5);
    if v.line.z > 1.5 {
        let edge = abs(v.local) - v.line.xy;
        let d = select(max(edge.x, edge.y), length(v.local) - v.line.x, v.line.z == 2.25);
        alpha = clamp(0.5 - d, 0., 1.);
        white = clamp(0.5 - scale - d, 0., 1.);
    }
    if v.line.z > 2.5 && v.line.z < 3.5 {
        // Clockwise triangle, with its upper-left tip at the input position.
        let a = -v.line.xy;
        let b = vec2<f32>(0., v.line.y);
        let c = vec2<f32>(v.line.x, v.line.y * 0.4);
        let ab = b - a;
        let bc = c - b;
        let ca = a - c;
        let pa = v.local - a;
        let pb = v.local - b;
        let pc = v.local - c;
        let d = max(max((ab.x * pa.y - ab.y * pa.x) / length(ab),
            (bc.x * pb.y - bc.y * pb.x) / length(bc)),
            (ca.x * pc.y - ca.y * pc.x) / length(ca));
        alpha = clamp(0.5 - d, 0., 1.);
        white = alpha - clamp(0.5 - scale - d, 0., 1.);
    }
    if v.line.z > 3.5 {
        let p = abs(v.local);
        let half_stroke = max(1., round(scale)) * 0.5;
        var d = min(max(p.x - v.line.x, p.y - half_stroke),
            max(p.y - v.line.y, p.x - half_stroke));
        if v.line.z > 4.5 {
            // Four square-ended arms with a clear center gap and a dark dot.
            let arm = abs(p - vec2<f32>(5. * scale)) - vec2<f32>(2. * scale);
            d = min(min(max(arm.x, p.y - half_stroke),
                max(arm.y, p.x - half_stroke)), max(p.x, p.y) - half_stroke);
        }
        alpha = clamp(0.75 * scale + 0.5 - d, 0., 1.);
        let dark = clamp(0.5 - d, 0., 1.);
        white = alpha - dark;
    }
    if v.line.z > 5.5 {
        let radius = v.line.x - scale;
        let ring = abs(length(v.local) - radius) - scale;
        let slash = max(abs(v.local.x + v.local.y) * 0.70710678 - scale,
            length(v.local) - radius);
        let d = min(ring, slash);
        let ink = clamp(0.5 - d, 0., 1.);
        let halo = clamp(scale + 0.5 - d, 0., 1.);
        return view_store(vec4<f32>(vec3<f32>(0.75, 0.025, 0.02) * ink
            + vec3<f32>(halo - ink), halo));
    }
    return view_store(vec4<f32>(vec3<f32>(white), alpha));
}

struct OverviewVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) ab: vec4<f32>,
    @location(2) @interpolate(flat) cd: vec4<f32>,
    @location(3) @interpolate(flat) outline: vec4<f32>,
    @location(4) @interpolate(flat) scale: f32,
    @location(5) @interpolate(flat) clip: vec4<f32>,
    @location(6) @interpolate(flat) halo: f32,
};
@vertex fn overview_vertex(@builtin(vertex_index) index: u32,
    @location(0) bounds: vec4<f32>, @location(1) ab: vec4<f32>, @location(2) cd: vec4<f32>,
    @location(3) outline: vec4<f32>, @location(4) scale: f32,
    @location(5) clip: vec4<f32>) -> OverviewVertex {
    let corners = array(vec2(0.,0.), vec2(1.,0.), vec2(0.,1.), vec2(0.,1.), vec2(1.,0.), vec2(1.,1.));
    let uv = corners[index];
    let point = bounds.xy + uv * bounds.zw;
    // Choose the more contrasting black/white surround once per vertex. A
    // constant white halo disappears with a light-colored outline in dark UI.
    let halo = select(1., 0., dot(outline.rgb, vec3(.2126,.7152,.0722)) > .179);
    return OverviewVertex(surface_clip(point), uv, ab, cd, outline, scale, clip, halo);
}
fn segment_distance(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = b-a;
    return length(p-a-d*clamp(dot(p-a,d)/max(dot(d,d),.000001),0.,1.));
}
@fragment fn overview_fragment(v: OverviewVertex) -> @location(0) vec4<f32> {
    let p = logical_surface(v.position.xy);
    if any(p < v.clip.xy) || any(p >= v.clip.xy+v.clip.zw) { discard; }
    let extent = camera.offset_document.zw;
    let point = v.uv * extent;
    let q = vec2(mip_coordinate(point.x, extent.x, camera.composite.y), mip_coordinate(point.y, extent.y, camera.composite.y));
    let size = vec2<f32>(textureDimensions(navigator));
    let uv = (q + .5) / size;
    let footprint = fwidth(v.uv);
    var sample = canvas_linear(paper_backed(sample_float(navigator, linear_sampler, uv, 0.)));
    if max(footprint.x * size.x, footprint.y * size.y) > 4. {
        sample = vec4(0.);
        for (var y = 0u; y < 4u; y++) { for (var x = 0u; x < 4u; x++) {
            let offset = (vec2(f32(x), f32(y)) + .5) / 4. - .5;
            sample += canvas_linear(paper_backed(sample_float(navigator, linear_sampler, uv + offset * footprint, 0.))) / 16.;
        }}
    }
    let paint = proof_artwork(sample, point);
    let scale = v.scale;
    let checker = transparency_checker(p, 8. * scale);
    var rgb = view_working_rgb(paint.rgb) + vec3(checker) * (1.-paint.a);
    let edge = min(min(segment_distance(p,v.ab.xy,v.ab.zw),segment_distance(p,v.ab.zw,v.cd.xy)),
                   min(segment_distance(p,v.cd.xy,v.cd.zw),segment_distance(p,v.cd.zw,v.ab.xy)));
    rgb = mix(rgb,vec3(v.halo),clamp(1.5*scale+.5-edge,0.,1.));
    rgb = mix(rgb,view_ui_rgb(v.outline.rgb),clamp(.75*scale+.5-edge,0.,1.));
    if camera.viewport.z > .5 { rgb = display_color(rgb); }
    let opacity = v.outline.a;
    return view_store(vec4(rgb * opacity,opacity));
}

struct PickerVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) geometry: vec4<f32>,
    @location(2) @interpolate(flat) sample: vec2<f32>,
    @location(3) @interpolate(flat) marks: vec3<f32>,
    @location(4) @interpolate(flat) original: vec4<f32>,
    @location(5) @interpolate(flat) candidate: vec4<f32>,
};
@vertex fn picker_vertex(@builtin(vertex_index) index: u32,
    @location(0) geometry: vec4<f32>, @location(1) sample: vec2<f32>, @location(2) marks: vec3<f32>,
    @location(3) original: vec4<f32>, @location(4) candidate: vec4<f32>) -> PickerVertex {
    let corners = array(vec2(-1.,-1.),vec2(1.,-1.),vec2(-1.,1.),vec2(-1.,1.),vec2(1.,-1.),vec2(1.,1.));
    let local = corners[index] * (geometry.w + 2.);
    return PickerVertex(surface_clip(geometry.xy + local * geometry.z), local, geometry, sample, marks, original, candidate);
}
// A small stacked-layer glyph accompanies the aim mark for raw-layer sampling.
fn picker_layer_mark(p: vec2<f32>, center: vec2<f32>) -> f32 {
    let q = p - center;
    let top = min(segment_distance(q,vec2(-3.5,0.),vec2(0.,-2.)),segment_distance(q,vec2(0.,-2.),vec2(3.5,0.)));
    let bottom = min(segment_distance(q,vec2(-3.5,0.),vec2(0.,2.)),segment_distance(q,vec2(0.,2.),vec2(3.5,0.)));
    let back = min(segment_distance(q,vec2(-3.5,2.8),vec2(0.,4.8)),segment_distance(q,vec2(0.,4.8),vec2(3.5,2.8)));
    return min(min(top,bottom),back)-.32;
}
@fragment fn picker_fragment(v: PickerVertex) -> @location(0) vec4<f32> {
    let p = v.local;
    let aa = 1. / v.geometry.z;
    if v.marks.x > .5 {
        // Pipette tip is exactly at the sampled point, with contrasting outlines.
        let q = vec2((p.x-p.y)*.70710678, (p.x+p.y)*.70710678);
        let barrel = max(abs(q.x-10.)-6., abs(q.y)-2.5);
        let cap = max(abs(q.x-18.)-2., abs(q.y)-5.);
        let tip = segment_distance(p,vec2(0.),vec2(4.,-4.))-.65;
        var d = min(min(abs(barrel)-.65,cap), tip);
        if v.marks.y > .5 { d = min(d,picker_layer_mark(p,vec2(9.,8.))); }
        let coverage = clamp((1.2+aa-d)/aa,0.,1.);
        let ink = clamp((aa*.5-d)/aa,0.,1.);
        return view_store(vec4(vec3(coverage-ink),coverage));
    }
    let radius = length(p);
    let rim = v.geometry.w;
    let inner = rim * 16. / 23.;
    let coverage = clamp((rim+aa*.5-radius)/aa,0.,1.);
    if coverage <= 0. { discard; }
    let sample_surface = v.sample + p * v.geometry.z * .5;
    let point = vec2(dot(camera.inverse.xz,sample_surface),dot(camera.inverse.yw,sample_surface)) + camera.offset_document.xy;
    var rgb = view_ui_rgb(camera.surround.rgb);
    if v.marks.z > .5 {
        let checker = transparency_checker(p, 8.);
        rgb = select(vec3(checker),view_working_rgb(v.candidate.rgb),v.candidate.a>0.);
    } else if all(point >= vec2(0.)) && all(point < camera.offset_document.zw) {
        let paint = proof_artwork(paper_composite(artwork_at(point,camera.inverse.xy*.5,camera.inverse.zw*.5),point,camera.inverse.xy*.5,camera.inverse.zw*.5),point);
        let checker = transparency_checker(point, 16.);
        rgb = view_working_rgb(paint.rgb) + vec3(checker)*(1.-paint.a);
    }
    var ring = view_working_rgb(select(v.candidate.rgb,v.original.rgb,p.y>=0.));
    let light = clamp(-p.y/rim*.5+.5,0.,1.);
    // Hairline edge reflections stay inside the glass, with no outer stroke or shadow.
    let outer_light = exp(-pow((radius-rim+.45)/.38,2.));
    let outer_dark = exp(-pow((radius-rim+.05)/.22,2.));
    let inner_light = exp(-pow((radius-inner-.25)/.42,2.));
    ring = mix(ring,vec3(1.),outer_light*(.08+.12*light));
    ring = mix(ring,vec3(.04),outer_dark*.12);
    ring = mix(ring,vec3(1.-light),inner_light*.12);
    // One physical pixel of analytic coverage also smooths the interior circle.
    rgb = mix(rgb,ring,clamp((radius-inner+aa*.5)/aa,0.,1.));
    let cross = min(segment_distance(p,vec2(-2.8,0.),vec2(2.8,0.)),
                    segment_distance(p,vec2(0.,-2.8),vec2(0.,2.8)))-.32;
    var mark = cross;
    if v.marks.y > .5 { mark = min(mark,picker_layer_mark(p,vec2(9.,-8.))); }
    // A fine white keyline, rather than a heavy halo, separates the aim from artwork.
    rgb = mix(rgb,vec3(1.),clamp((.35+aa*.5-mark)/aa,0.,1.));
    rgb = mix(rgb,vec3(.035),clamp((aa*.5-mark)/aa,0.,1.));
    if camera.viewport.z > .5 { rgb = display_color(rgb); }
    return view_store(vec4(rgb*coverage,coverage));
}

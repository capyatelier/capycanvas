struct CompactDab {
    c_ax: vec4<f32>,
    ay_packed: vec4<u32>,
}

struct DabExtra {
    color: vec4<f32>,
    params: vec4<f32>,
    grain_xform: vec4<f32>,
    fade_grain_lod: vec4<f32>,
    post: vec3<f32>,
    hit_id: u32,
}

struct TileJob {
    origin_x: u32,
    origin_y: u32,
    slot_idx: u32,
    sub_origin: u32,
    dab_start: u32,
    dab_count: u32,
    tile_size: u32,
    flags: u32,
}

struct AccumUniform {
    extent_rule_flags: vec4<u32>,
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_params: vec4<f32>,
    blend_params: vec4<u32>,
    grain_sharp: vec4<u32>,
}

@group(0) @binding(1) var<storage, read> jobs: array<TileJob>;
@group(0) @binding(2) var<storage, read> dab_buf: array<vec4<u32>>;
@group(1) @binding(0) var tip_tex: texture_2d_array<f32>;
@group(1) @binding(1) var grain_tex: texture_2d<f32>;
@group(1) @binding(2) var tip_sampler: sampler;
@group(1) @binding(3) var grain_sampler: sampler;
@group(1) @binding(4) var<uniform> frame: AccumUniform;

fn load_compact_dab(i: u32) -> CompactDab {
    return CompactDab(bitcast<vec4<f32>>(dab_buf[i * 2u]), dab_buf[i * 2u + 1u]);
}
fn load_dab_extra(i: u32) -> DabExtra {
    let b = frame.grain_sharp.w + i * 5u;
    let w4 = dab_buf[b + 4u];
    return DabExtra(
        bitcast<vec4<f32>>(dab_buf[b]), bitcast<vec4<f32>>(dab_buf[b + 1u]),
        bitcast<vec4<f32>>(dab_buf[b + 2u]), bitcast<vec4<f32>>(dab_buf[b + 3u]), bitcast<vec3<f32>>(w4.xyz), w4.w,
    );
}

const FLAG_HAS_GRAIN: u32 = 1u;
const FLAG_INVERT_GRAIN: u32 = 2u;
const FLAG_HAS_EXTRA: u32 = 4u;
const FLAG_NO_AA: u32 = 8u;
const FLAG_MOVING_GRAIN: u32 = 16u;
const FLAG_TILT_FADE: u32 = 32u;
const FLAG_ORDERED_TIP: u32 = 64u;
const FLAG_CLASSIC_LOD: u32 = 128u;
const FLAG_SHARP_GRAIN: u32 = 256u;
const FLAG_DIRECT_FEEDBACK: u32 = 512u;
const FLAG_DIRECT_SEPARATE: u32 = 1024u;
const FLAG_ALPHA_LOCKED: u32 = 2048u;

fn post_ordered_mask(loc_y: f32, m_in: f32, lod: f32, grad_k: f32, post: vec3<f32>, direct: bool) -> f32 {
    var m = m_in;
    if !direct && grad_k > 0.0 {
        let g = 1.0 - grad_k * (1.0 - clamp(loc_y * post.x + 0.5, 0.0, 1.0));
        m *= g * g * g;
    }
    if post.y > 1.0 { m = clamp(post.y * m - post.z, 0.0, 1.0); }
    if !direct && lod < 0.0 { let s = min(-2.0 * lod, 1.0); m *= s * s; }
    return m;
}

fn tilt_fade(d: vec2<f32>, fade: vec2<f32>) -> f32 {
    return clamp(1.0 - dot(d, fade), 0.0, 1.0);
}

fn tip_local(world: vec2<f32>, center: vec2<f32>, ax: vec2<f32>, ay: vec2<f32>) -> vec2<f32> {
    let d = world - center;
    return vec2<f32>(dot(d, ax), dot(d, ay));
}

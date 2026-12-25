struct FinishSecondParams {
    grain_tile: vec4<f32>,
    grain_axes: vec4<f32>,
    grain_tone: vec4<f32>,
    finish_params: vec4<f32>,
    extent_flags: vec4<u32>,
    grain_lod: vec4<f32>,
}

struct FinishSecondJob {
    src_slot: u32,
    dst_slot: u32,
    origin_x: u32,
    origin_y: u32,
}

@group(0) @binding(0) var<storage, read_write> field_buf: array<vec2<u32>>;
@group(0) @binding(1) var<storage, read> jobs: array<FinishSecondJob>;
@group(0) @binding(2) var<uniform> params: FinishSecondParams;
@group(0) @binding(3) var grain_tex: texture_2d<f32>;
@group(0) @binding(4) var grain_sampler: sampler;

const FINISH_PER_STROKE_GRAIN: u32 = 1u;
const FINISH_INVERT_GRAIN: u32 = 2u;
const FINISH_SHARP_GRAIN: u32 = 4u;
const FINISH_NO_AA: u32 = 8u;
const FINISH_ORDERED: u32 = 16u;
const FINISH_HARD_CUT: u32 = 32u;

fn finish_second_sample(raw_s: f32, gx: u32, gy: u32, flags: u32) -> f32 {
    if raw_s <= 0.0 || gx >= params.extent_flags.x || gy >= params.extent_flags.y {
        return 0.0;
    }
    let laid = clamp(raw_s, 0.0, 1.0);
    let ordered = (flags & FINISH_ORDERED) != 0u;
    var a = laid;
    if ordered && params.finish_params.y > 0.0 {
        a = pool_ordered(a, params.finish_params.y);
    }
    if (flags & FINISH_PER_STROKE_GRAIN) != 0u && a > 0.0 {
        let world = vec2<f32>(f32(gx), f32(gy)) + vec2<f32>(0.5);
        let uv = canvas_grain_uv(world, params.grain_tile, params.grain_axes);
        let sharp = (flags & FINISH_SHARP_GRAIN) != 0u;
        let raw_g = sample_grain_raw(uv, params.grain_lod.x, sharp, vec2<u32>(params.grain_tone.zw), 15u);
        let g = adjust_grain(raw_g, params.grain_tone.x, params.grain_tone.y, (flags & FINISH_INVERT_GRAIN) != 0u);
        let gm = params.extent_flags.w;
        let x = apply_grain_mode(a, g, params.finish_params.x, gm);
        a = select(x, laid + enough_paint(laid) * (x - laid), (gm & 32u) != 0u && x > laid);
    }
    let cut = params.finish_params.z;
    if ordered && (flags & FINISH_HARD_CUT) != 0u {
        a = select(0.0, 1.0, a > cut);
    } else if cut > 0.0 {
        a = apply_alpha_threshold(a, cut, (flags & FINISH_NO_AA) != 0u);
    }
    return clamp(a * params.finish_params.w, 0.0, 1.0);
}

@compute @workgroup_size(16, 16)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    let job = jobs[wg.x];
    let ly = wg.y * 16u + lid.y;
    let word = ly * 16u + lid.x;
    let raw = field_buf[job.src_slot * 1024u + word];
    let dst_idx = job.dst_slot * 1024u + word;
    if (raw.x | raw.y) == 0u {
        field_buf[dst_idx] = vec2<u32>(0u, 0u);
        return;
    }
    let p01 = unpack2x16unorm(raw.x);
    let p23 = unpack2x16unorm(raw.y);
    let gx0 = job.origin_x + lid.x * 4u;
    let gy = job.origin_y + ly;
    let flags = params.extent_flags.z;
    let o0 = finish_second_sample(p01.x, gx0, gy, flags);
    let o1 = finish_second_sample(p01.y, gx0 + 1u, gy, flags);
    let o2 = finish_second_sample(p23.x, gx0 + 2u, gy, flags);
    let o3 = finish_second_sample(p23.y, gx0 + 3u, gy, flags);
    field_buf[dst_idx] = vec2<u32>(pack2x16unorm(vec2<f32>(o0, o1)), pack2x16unorm(vec2<f32>(o2, o3)));
}

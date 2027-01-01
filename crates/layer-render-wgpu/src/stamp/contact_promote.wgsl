struct ContactPromoteParams {
    pigment_opacity: vec4<f32>,
    page_origin_extent: vec4<u32>,
    flags_count: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: ContactPromoteParams;
@group(0) @binding(1) var<storage, read> jobs: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> src_buf: array<f32>;
@group(0) @binding(3) var<storage, read_write> dst_buf: array<f32>;
@group(0) @binding(4) var base_tex: texture_2d<f32>;

const CONTACT_PROMOTE_HAS_BASE: u32 = 1u;
const CONTACT_PROMOTE_PERCEPTUAL: u32 = 2u;
const CONTACT_PROMOTE_DENSE_DST: u32 = 4u;
const CONTACT_PROMOTE_SRC_MIXED: u32 = 8u;
const CONTACT_PROMOTE_BASE_U8: u32 = 16u;

fn load_promote_base(p: vec2<i32>, base_u8: bool) -> vec4<f32> {
    let raw = textureLoad(base_tex, p, 0);
    if !base_u8 {
        return raw;
    }
    if raw.a <= 0.0 {
        return vec4<f32>(0.0);
    }
    let rgb = sdr_decode(clamp(raw.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), WORKING_SPACE);
    return vec4<f32>(rgb * raw.a, raw.a);
}

@compute @workgroup_size(8, 8)
fn main(
    @builtin(workgroup_id) wg: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
) {
    if wg.x >= params.flags_count.y {
        return;
    }
    let job = jobs[wg.x];
    let bx = wg.y & 7u;
    let by = wg.y >> 3u;
    let lx = (bx << 3u) + lid.x;
    let ly = (by << 3u) + lid.y;
    let px = job.z + lx;
    let py = job.w + ly;
    let world_x = params.page_origin_extent.x + px;
    let world_y = params.page_origin_extent.y + py;
    let flags = params.flags_count.x;
    let dense_dst = (flags & CONTACT_PROMOTE_DENSE_DST) != 0u;
    let dst_idx = select(job.y * 4096u + ly * 64u + lx, job.y + py * 256u + px, dense_dst) * 5u;
    if world_x >= params.page_origin_extent.z || world_y >= params.page_origin_extent.w {
        dst_buf[dst_idx] = 0.0;
        dst_buf[dst_idx + 1u] = 0.0;
        dst_buf[dst_idx + 2u] = 0.0;
        dst_buf[dst_idx + 3u] = 0.0;
        dst_buf[dst_idx + 4u] = 0.0;
        return;
    }
    if job.x != 0xffffffffu && (flags & CONTACT_PROMOTE_SRC_MIXED) != 0u {
        let src_idx = (job.x * 4096u + ly * 64u + lx) * 5u;
        dst_buf[dst_idx] = src_buf[src_idx];
        dst_buf[dst_idx + 1u] = src_buf[src_idx + 1u];
        dst_buf[dst_idx + 2u] = src_buf[src_idx + 2u];
        dst_buf[dst_idx + 3u] = src_buf[src_idx + 3u];
        dst_buf[dst_idx + 4u] = src_buf[src_idx + 4u];
        return;
    }
    var base = vec4<f32>(0.0);
    if (flags & CONTACT_PROMOTE_HAS_BASE) != 0u {
        base = load_promote_base(vec2<i32>(i32(px), i32(py)), (flags & CONTACT_PROMOTE_BASE_U8) != 0u);
    }
    if job.x == 0xffffffffu {
        dst_buf[dst_idx] = base.r;
        dst_buf[dst_idx + 1u] = base.g;
        dst_buf[dst_idx + 2u] = base.b;
        dst_buf[dst_idx + 3u] = base.a;
        dst_buf[dst_idx + 4u] = 0.0;
        return;
    }
    let c = src_buf[job.x * 4096u + ly * 64u + lx];
    let a = clamp(c * params.pigment_opacity.w, 0.0, 1.0);
    var out_col = base;
    if a > 0.0 {
        let perceptual = (flags & CONTACT_PROMOTE_PERCEPTUAL) != 0u;
        let dst = select(base, working_encode(base), perceptual);
        let mixed = dst * (1.0 - a) + vec4<f32>(params.pigment_opacity.xyz * a, a);
        out_col = select(mixed, working_decode(mixed), perceptual);
    }
    dst_buf[dst_idx] = out_col.r;
    dst_buf[dst_idx + 1u] = out_col.g;
    dst_buf[dst_idx + 2u] = out_col.b;
    dst_buf[dst_idx + 3u] = out_col.a;
    dst_buf[dst_idx + 4u] = c;
}

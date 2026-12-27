struct Params {
    size: vec4<u32>,
    aux: vec4<u32>,
    values: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<f32>;
@group(0) @binding(2) var<storage, read> wbuf: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> in2: array<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<vec4<F>>;
@group(0) @binding(5) var src_tex: texture_2d<f32>;

fn w_vec4_f32(v2_off: u32, idx4: u32) -> vec4<f32> {
    let base = v2_off + (idx4 * 2u);
    return vec4<f32>(bitcast<vec2<f32>>(wbuf[base]), bitcast<vec2<f32>>(wbuf[base + 1u]));
}

@compute @workgroup_size(8, 8, 1)
fn finalize_image(@builtin(global_invocation_id) gid: vec3<u32>) {
    let dst_size = p.size.x;
    let ww = p.size.y;
    let hh = p.size.z;
    let y_start = p.size.w & 65535u;
    let y_end = (p.size.w >> 16u) & 65535u;
    let x = gid.x;
    let y = y_start + gid.y;
    if x >= dst_size || y >= y_end {
        return;
    }
    let idx = (y * dst_size) + x;
    if x < ww && y < hh {
        let in_base = idx * 4u;
        let inv_w = 1.0 / max(in0[in_base + 3u], 1e-6);
        let r = ((in0[in_base] * inv_w) - 123.675) / 58.395;
        let g = ((in0[in_base + 1u] * inv_w) - 116.28) / 57.12;
        let b = ((in0[in_base + 2u] * inv_w) - 103.53) / 57.375;
        out[idx] = vec4<F>(F(r), F(g), F(b), F(0.0));
    } else {
        out[idx] = vec4<F>(F(0.0));
    }
}

@compute @workgroup_size(64, 1, 1)
fn mask_in_pack(@builtin(global_invocation_id) gid: vec3<u32>) {
    let mode = p.size.x;
    let count = p.size.y;
    let i = gid.x;
    if i >= count {
        return;
    }
    if mode == 0u {
        out[i] = vec4<F>(F(in0[i]), F(0.0), F(0.0), F(0.0));
    } else if mode == 1u {
        let b = i * 2u;
        out[i] = vec4<F>(F(in0[b]), F(in0[b + 1u]), F(0.0), F(0.0));
    } else {
        let b = i * 3u;
        out[i] = vec4<F>(F(in0[b]), F(in0[b + 1u]), F(in0[b + 2u]), F(0.0));
    }
}

@compute @workgroup_size(1, 1, 1)
fn any_positive(@builtin(global_invocation_id) gid: vec3<u32>) {
    let count = p.size.x;
    var found = false;
    for (var i = 0u; i < count; i = i + 1u) {
        if in0[i] > 0.0 {
            found = true;
            break;
        }
    }
    out[0] = vec4<F>(select(F(0.0), F(1.0), found), F(0.0), F(0.0), F(0.0));
}

@compute @workgroup_size(64, 1, 1)
fn prompt_embed_pts(@builtin(global_invocation_id) gid: vec3<u32>) {
    let d4 = p.size.x & 65535u;
    let guesses = (p.size.x >> 16u) & 65535u;
    let n_pts = p.size.y;
    let mt_v2 = p.size.z;
    let pe_count = p.size.w;
    let g_v2 = p.aux.x;
    let pe_v2 = p.aux.y;
    let nap_v2 = p.aux.z;
    let tok_v2 = p.aux.w;
    let img_size = p.values.x;

    let token_prefix = 1u + guesses;
    let total_tok = token_prefix + n_pts;
    let c4 = gid.x;
    let tok = gid.y;
    if tok >= total_tok || c4 >= d4 {
        return;
    }
    let out_idx = (tok * d4) + c4;
    if tok == 0u {
        out[out_idx] = vec4<F>(w_vec4_f32(tok_v2, c4));
        return;
    }
    if tok < token_prefix {
        out[out_idx] = vec4<F>(w_vec4_f32(mt_v2, ((tok - 1u) * d4) + c4));
        return;
    }
    let pi = tok - token_prefix;
    let px = in0[pi * 3u];
    let py = in0[(pi * 3u) + 1u];
    let lab = i32(round(in0[(pi * 3u) + 2u]));
    if lab == -1 {
        out[out_idx] = vec4<F>(w_vec4_f32(nap_v2, c4));
        return;
    }
    let half_d4 = d4 / 2u;
    let tau = 6.283185307179586;
    let cx = ((2.0 * ((px + 0.5) / img_size)) - 1.0) * tau;
    let cy = ((2.0 * ((py + 0.5) / img_size)) - 1.0) * tau;
    let hc4 = select(c4 - half_d4, c4, c4 < half_d4);
    let ang = (cx * w_vec4_f32(g_v2, hc4)) + (cy * w_vec4_f32(g_v2, half_d4 + hc4));
    var v = select(cos(ang), sin(ang), c4 < half_d4);
    if lab >= 0 && u32(lab) < pe_count {
        v = v + w_vec4_f32(pe_v2, (u32(lab) * d4) + c4);
    }
    out[out_idx] = vec4<F>(v);
}

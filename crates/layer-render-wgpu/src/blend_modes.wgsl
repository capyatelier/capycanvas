// Layer blend modes on straight colors. Float documents clamp no result; Unit
// modes clamp their operands to [0, 1], and Soft Light adds back what a float
// backdrop holds outside it. Perceptual Soft Light is Photoshop's formula, and
// Linear Soft Light the W3C one.
fn blend_luma(code: u32) -> vec3<f32> {
    return select(WORKING_LUMA, vec3<f32>(.3, .59, .11), (code & (BLEND_PERCEPTUAL | BLEND_ORDERED)) != 0u);
}
fn blend_set_lum(c: vec3<f32>, l: f32, weights: vec3<f32>, extended: bool, ordered: bool) -> vec3<f32> {
    var r = select((c + l) - dot(c, weights), c + (l - dot(c, weights)), ordered);
    let p = select(l, dot(r, weights), ordered);
    let low = min(r.r, min(r.g, r.b));
    let high = max(r.r, max(r.g, r.b));
    if low < 0. { r = vec3<f32>(p) + (r - p) * p / max(p - low, .000001); }
    if !extended && high > 1. { r = vec3<f32>(p) + (r - p) * (1. - p) / max(high - p, .000001); }
    return r;
}
fn blend_sat(c: vec3<f32>) -> f32 { return max(c.r,max(c.g,c.b)) - min(c.r,min(c.g,c.b)); }
fn blend_set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let low = min(c.r,min(c.g,c.b)); let high = max(c.r,max(c.g,c.b));
    if high <= low { return vec3<f32>(0.); }
    return (c-low)*s/(high-low);
}
fn blend_hard_light(other: vec3<f32>, top: vec3<f32>, ordered: bool) -> vec3<f32> {
    let t = 2. * top - 1.;
    let hi = select(1. - 2. * (1. - other) * (1. - top), other + t - other * t, ordered);
    return select(2. * other * top, hi, top > vec3<f32>(.5));
}
fn blend_color_burn(s: vec3<f32>, d: vec3<f32>, ordered: bool) -> vec3<f32> {
    let burned = 1. - min(vec3<f32>(1.), (1. - d) / max(s, vec3<f32>(select(BLEND_DIVISOR, 1e-30, ordered))));
    return select(select(burned, vec3<f32>(0.), s <= vec3<f32>(0.)), vec3<f32>(1.), d >= vec3<f32>(1.));
}
fn blend_color_dodge(s: vec3<f32>, d: vec3<f32>, ordered: bool) -> vec3<f32> {
    let dodged = min(vec3<f32>(1.), d / max(1. - s, vec3<f32>(select(BLEND_DIVISOR, 1e-30, ordered))));
    return select(select(dodged, vec3<f32>(1.), s >= vec3<f32>(1.)), vec3<f32>(0.), d <= vec3<f32>(0.));
}
fn blend(s: vec3<f32>, d: vec3<f32>, code: u32) -> vec3<f32> {
    let ordered = (code & BLEND_ORDERED) != 0u;
    let extended = !ordered && (code & BLEND_FLOAT) != 0u;
    let weights = blend_luma(code);
    let zero = vec3<f32>(0.); let one = vec3<f32>(1.);
    let su = clamp(s,zero,one); let du = clamp(d,zero,one);
    switch blend_mode(code) {
        case 1u: { return s*d; }
        case 2u: {
            if extended { return s+d-min(s,one)*min(d,one); }
            return s+d-s*d;
        }
        case 3u, 25u: {
            if extended { return s+d; }
            return min(s+d,one);
        }
        case 4u: { return blend_hard_light(su, du, ordered); }
        case 5u: {
            if !ordered && (code & BLEND_PERCEPTUAL) != 0u {
                return select(2.*du*su+du*du*(1.-2.*su),2.*du*(1.-su)+sqrt(du)*(2.*su-1.),su>vec3<f32>(.5));
            }
            let curve = select(((16.*du-12.)*du+4.)*du,sqrt(du),du>vec3<f32>(.25));
            let soft = select(du-(1.-2.*su)*du*(1.-du),du+(2.*su-1.)*(curve-du),su>vec3<f32>(.5));
            return select(soft,soft+(d-du),extended);
        }
        case 6u: { return blend_set_lum(s, dot(d, weights), weights, extended, ordered); }
        case 7u: { return min(s,d); }
        case 8u: { return max(s,d); }
        case 9u: { return blend_color_burn(su, du, ordered); }
        case 10u: { return max(s+d-1.,zero); }
        case 11u, 26u: { return blend_color_dodge(su, du, ordered); }
        case 12u: { return blend_hard_light(du, su, ordered); }
        case 13u: {
            if ordered {
                let hi = blend_color_dodge(2. * (su - .5), du, true);
                return select(hi, blend_color_burn(2. * su, du, true), su <= vec3<f32>(.5));
            }
            let lo = blend_color_burn(2. * su, du, false);
            let r = select(blend_color_dodge(2. * su - 1., du, false), lo, su < vec3<f32>(.5));
            return select(select(r, one, su >= one), zero, su <= zero);
        }
        case 14u: {
            let r = d+2.*s-1.;
            if extended { return max(r,zero); }
            return clamp(r,zero,one);
        }
        case 15u: {
            let r = select(max(d,2.*s-1.),min(d,2.*s),s<vec3<f32>(.5));
            if extended { return r; }
            return clamp(r,zero,one);
        }
        case 16u: {
            if ordered { return select(zero, one, su + du >= one); }
            return select(zero, one, (su + du > one) | (du >= one));
        }
        case 17u: { return abs(d-s); }
        case 18u: { return su+du-2.*su*du; }
        case 19u: { return max(d-s,zero); }
        case 20u: {
            let divided = d / max(s, vec3<f32>(select(BLEND_DIVISOR, 1e-30, ordered)));
            if extended { return divided; }
            return select(min(divided, one), select(zero, one, d > zero), s <= zero);
        }
        case 21u: { return blend_set_lum(blend_set_sat(s, blend_sat(d)), dot(d, weights), weights, extended, ordered); }
        case 22u: { return blend_set_lum(blend_set_sat(d, blend_sat(s)), dot(d, weights), weights, extended, ordered); }
        case 23u: { return blend_set_lum(d, dot(s, weights), weights, extended, ordered); }
        case 27u: { return select(d,s,dot(s,weights)<dot(d,weights)); }
        case 28u: { return select(d,s,dot(s,weights)>dot(d,weights)); }
        default: { return s; }
    }
}
fn blend_glows(code: u32) -> bool {
    return blend_mode(code)==25u || blend_mode(code)==26u;
}
fn blend_opacity(color: vec4<f32>, opacity: f32) -> vec4<f32> {
    return bitcast<vec4<f32>>(select(bitcast<vec4<u32>>(color * opacity), bitcast<vec4<u32>>(color), opacity == 1.));
}
fn blend_glow(src: vec4<f32>, dst: vec4<f32>, code: u32, clip: bool) -> vec4<f32> {
    if blend_mode(code)==25u {
        let a = select(min(src.a+dst.a,1.),dst.a,clip);
        let rgb = dst.rgb+src.rgb*select(1.,dst.a,clip);
        if (code & BLEND_FLOAT) != 0u {return vec4<f32>(rgb,a);}
        return vec4<f32>(min(rgb,vec3<f32>(a)),a);
    }
    let d = working_unassociate(dst);
    let du = clamp(d,vec3<f32>(0.),vec3<f32>(1.));
    let dodged = (d - du + blend_color_dodge(clamp(src.rgb, vec3<f32>(0.), vec3<f32>(1.)), du, false)) * dst.a;
    if clip {return vec4<f32>(dodged,dst.a);}
    return vec4<f32>(src.rgb*(1.-dst.a)+dodged,src.a+dst.a*(1.-src.a));
}
// Premultiplied source over a premultiplied backdrop.
fn blend_composite(src: vec4<f32>, dst: vec4<f32>, code: u32) -> vec4<f32> {
    if (bitcast<u32>(src.a)&0x7fffffffu)==0u {return dst;}
    if (bitcast<u32>(dst.a)&0x7fffffffu)==0u {return src;}
    if blend_mode(code)==0u {return src+dst*(1.-src.a);}
    if blend_glows(code) {return blend_glow(src,dst,code,false);}
    let b = blend(working_unassociate(src),working_unassociate(dst),code);
    return vec4<f32>((1.-src.a)*dst.rgb+(1.-dst.a)*src.rgb+src.a*dst.a*b,src.a+dst.a*(1.-src.a));
}
fn blend_layer(src: vec4<f32>, dst: vec4<f32>, code: u32, clip: bool) -> vec4<f32> {
    if (bitcast<u32>(src.a)&0x7fffffffu)==0u {return dst;}
    let mode = blend_mode(code);
    if (bitcast<u32>(dst.a)&0x7fffffffu)==0u {return select(src,vec4<f32>(0.),clip || mode==29u);}
    if mode==29u {return min(dst,src+dst*(1.-src.a));}
    if mode==30u {return select(dst+src*(1.-dst.a),dst,clip);}
    if mode==0u {
        if clip {return vec4<f32>(src.rgb*dst.a+dst.rgb*(1.-src.a),dst.a);}
        return src+dst*(1.-src.a);
    }
    if blend_glows(code) {return blend_glow(src,dst,code,clip);}
    let b = blend(working_unassociate(src),working_unassociate(dst),code);
    if clip {return vec4<f32>(working_mix(dst.rgb,b*dst.a,src.a),dst.a);}
    return vec4<f32>((1.-src.a)*dst.rgb+(1.-dst.a)*src.rgb+src.a*dst.a*b,src.a+dst.a*(1.-src.a));
}
// A clipped source blends only where its base has coverage, keeping that alpha.
fn blend_clip(src: vec4<f32>, dst: vec4<f32>, code: u32) -> vec4<f32> {
    if (bitcast<u32>(src.a)&0x7fffffffu)==0u {return dst;}
    if (bitcast<u32>(dst.a)&0x7fffffffu)==0u {return vec4<f32>(0.);}
    if blend_mode(code)==0u {return vec4<f32>(src.rgb*dst.a+dst.rgb*(1.-src.a),dst.a);}
    if blend_glows(code) {return blend_glow(src,dst,code,true);}
    let b = blend(working_unassociate(src),working_unassociate(dst),code);
    return vec4<f32>(working_mix(dst.rgb,b*dst.a,src.a),dst.a);
}

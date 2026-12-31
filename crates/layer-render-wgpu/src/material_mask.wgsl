fn mask_relief() -> bool {
    return contact_feature(64u, style.contact_a.z > 0.5);
}

fn laid_on_mask(dab: Dab, world: vec2<f32>, field: vec2<f32>) -> vec2<f32> {
    let footprint = footprint_and_start(dab, world, field, 0.0, true);
    if mask_relief() { return vec2<f32>(footprint.x, 0.0); }
    return vec2<f32>(brush_alpha(dab, footprint.x), brush_alpha(dab, footprint.y)) * style.canvas_opacity.z;
}

fn mask_increment(dab: Dab, laid: vec2<f32>) -> f32 {
    if dab.texture_sign.x != 3.0 && laid.x >= 1.0 { return 1.0; }
    return clamp((laid.x - laid.y) / max(1.0 - laid.y, 0.000001), 0.0, 1.0);
}

struct Claims { strongest: f32, sum: f32 }

fn mask_strength(dab: Dab, laid: vec2<f32>) -> f32 {
    if mask_relief() { return laid.x; }
    return mask_increment(dab, laid) / style.canvas_opacity.z;
}

fn idle_claims() -> Claims {
    return Claims(0.0, f32(contact_copies()));
}

fn with_claim(claims: Claims, strength: f32) -> Claims {
    let strongest = max(claims.strongest, strength);
    return Claims(strongest, claims.sum * symmetry_claim(claims.strongest - strongest)
        + symmetry_claim(strength - strongest) - symmetry_claim(-strongest));
}

fn mask_alpha(dab: Dab, laid: vec2<f32>, claims: f32, selected: f32) -> f32 {
    if mask_relief() {
        return (1.0 - exp(-6.0 * laid.x / claims * abs(dab.flow) * dab.color.a * style.canvas_opacity.z)) * selected;
    }
    if !CONTACT_COPIES { return mask_increment(dab, laid * selected); }
    return mask_increment(dab, (1.0 - pow(1.0 - laid, vec2<f32>(1.0 / claims))) * selected);
}

@compute @workgroup_size(32, 2)
fn compute_mask(@builtin(global_invocation_id) invocation: vec3<u32>) {
    let bounds = material_sources.pages[0];
    let pixel = invocation.xy + bounds.xy;
    if any(pixel >= bounds.zw) { return; }
    load_dry_destination(pixel);
    var value = dry_original(vec2<i32>(pixel)).r;
    let world = render_target.origin_extent.xy + vec2<f32>(pixel) + 0.5;
    let field = contact_field(world);
    let selected = brush_selection_at(world);
    let skip_tag = preview_skip_tag(world, 0u);
    let range = material_sources.header.zw;
    let end = range.x + range.y;
    var at = range.x;
    var first = at;
    var claims = idle_claims();
    var claiming = CONTACT_COPIES;
    while at < end {
        let dab = dabs[at];
        let last = !CONTACT_COPIES || at + 1u >= end || !joins_contact(dabs[at + 1u]);
        var laid = vec2<f32>(0.0);
        if !preview_skips(dab, world, skip_tag) { laid = laid_on_mask(dab, world, field); }
        if claiming {
            claims = with_claim(claims, mask_strength(dab, laid));
            claiming = !last;
            at = select(at + 1u, first, last);
            continue;
        }
        if laid.x > 0.0 {
            let share = claims.sum * symmetry_claim(claims.strongest - mask_strength(dab, laid));
            let alpha = mask_alpha(dab, laid, max(share, 1.0), selected);
            value = value * (1.0 - alpha) + select(dab.color.r * alpha, 0.0, style.operation.w != 0u);
        }
        at += 1u;
        if last { first = at; claims = idle_claims(); claiming = CONTACT_COPIES; }
    }
    store_dry_color(pixel, vec4<f32>(value, 0.0, 0.0, 1.0));
}

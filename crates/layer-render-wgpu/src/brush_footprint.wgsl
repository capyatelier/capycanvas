// Pure brush coverage shared by artwork and scalar mask painting.
override FOOTPRINT_GRAIN: bool = true;

fn footprint_and_start(dab: Dab, world: vec2<f32>, field: vec2<f32>, held:f32, required:bool) -> vec2<f32> {
    if contact_feature(64u,style.contact_a.z>0.5) {
        return relief_contact(dab,world,field.y,held,required);
    }
    if contact_feature(1u, style.contact_a.x > 0.5) {
        return evolving_contact(dab, world, field);
    }
    return vec2<f32>(brush_footprint(dab, world, field), 0.0);
}

fn on_painted_side(dab: Dab, world: vec2<f32>) -> vec2<f32> {
    return select(world, vec2<f32>(2.0 * dab.center.x - world.x, world.y), contact_side(dab) < 0.0);
}

fn evolving_contact(dab: Dab, world: vec2<f32>, field: vec2<f32>) -> vec2<f32> {
    let side = contact_side(dab);
    let turned = vec2<f32>(side, 1.0);
    return evolving_contact_prepared(on_painted_side(dab, world), dab.center, dab.radii, dab.rotation * turned, dab.motion * turned,
        dab.previous * vec4<f32>(1.0, 1.0, turned), dab.contact, dab.previous_contact * vec4<f32>(1.0, side, 1.0, 1.0), dab.hardness, field,
        dab.metric * vec4<f32>(turned, turned.yx), dab.invariants.xy);
}

fn brush_footprint(dab: Dab, world: vec2<f32>, field: vec2<f32>) -> f32 {
    if contact_feature(64u,style.contact_a.z>0.5) { return relief_contact(dab,world,field.y,0.0,true).x; }
    if contact_feature(1u, style.contact_a.x > 0.5) { return evolving_contact(dab, world, field).x; }
    let delta = world - dab.center;
    let local = rotate(delta, dab.rotation.x, -dab.rotation.y) / max(dab.radii, vec2<f32>(0.005));
    var coverage = tip_coverage(
        style.flags.x > 0.5,
        primary_texture,
        local,
        dab.texture_sign,
        dab.hardness,
        min(dab.radii.x, dab.radii.y),
    );
    if coverage <= 0.0 { return 0.0; }
    if FOOTPRINT_GRAIN && style.flags.y > 0.5 {
        coverage *= mix(1.0, paper_sample(grain_texture, brush_sampler, world, style.grain, style.grain_axes),
            clamp(dab.material.x * style.flags.z, 0.0, 1.0));
    }
    if coverage < style.edges.w { return 0.0; }
    return coverage;
}

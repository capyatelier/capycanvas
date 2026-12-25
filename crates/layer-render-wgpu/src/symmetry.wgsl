fn symmetry_sections(guide: vec4<f32>) -> u32 {
    return max(u32(abs(guide.w)), 1u);
}

fn symmetry_reflects(guide: vec4<f32>, k: u32) -> bool {
    return guide.w > 0.0 && (k & 1u) == 1u;
}

fn symmetry_angle(guide: vec4<f32>, k: u32) -> f32 {
    if k == 0u { return 0.0; }
    let section = 6.2831853 / abs(guide.w);
    return select(f32(k) * section, 2.0 * guide.z + f32(k + 1u) * section, symmetry_reflects(guide, k));
}

fn symmetry_turned(guide: vec4<f32>, k: u32, r: vec2<f32>) -> vec2<f32> {
    if k == 0u { return r; }
    let reflected = symmetry_reflects(guide, k);
    let angle = symmetry_angle(guide, k);
    let c = cos(angle);
    let s = sin(angle);
    return select(vec2<f32>(c * r.x - s * r.y, s * r.x + c * r.y), vec2<f32>(c * r.x + s * r.y, s * r.x - c * r.y), reflected);
}

fn symmetry_image(guide: vec4<f32>, k: u32, pos: vec2<f32>) -> vec2<f32> {
    if k == 0u { return pos; }
    return guide.xy + symmetry_turned(guide, k, pos - guide.xy);
}

fn symmetry_source(guide: vec4<f32>, copy: u32, pos: vec2<f32>) -> vec2<f32> {
    if copy == 0u { return pos; }
    let sections = symmetry_sections(guide);
    return symmetry_image(guide, select((sections - copy) % sections, copy, symmetry_reflects(guide, copy)), pos);
}

fn symmetry_section(guide: vec4<f32>, pos: vec2<f32>) -> u32 {
    let sections = symmetry_sections(guide);
    let middle = guide.z + 3.1415927 / f32(sections);
    var nearest = 0u;
    var reach = -1e30;
    for (var k = 0u; k < sections; k++) {
        let along = dot(symmetry_source(guide, k, pos) - guide.xy, vec2<f32>(cos(middle), sin(middle)));
        if along > reach { nearest = k; reach = along; }
    }
    return nearest;
}

fn symmetry_claim(lead: f32) -> f32 {
    return exp(clamp(64.0 * lead, -40.0, 40.0));
}

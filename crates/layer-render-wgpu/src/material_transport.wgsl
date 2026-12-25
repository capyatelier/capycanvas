const MIX_OKLAB:u32=1u;
const MIX_CLASSIC:u32=2u;

fn load_neighborhood(index: i32, coordinate: vec2<i32>) -> vec4<f32> {
    switch index {
        case 0: { return textureLoad(source_00, coordinate, 0); }
        case 1: { return textureLoad(source_10, coordinate, 0); }
        case 2: { return textureLoad(source_20, coordinate, 0); }
        case 3: { return textureLoad(source_01, coordinate, 0); }
        case 4: { return textureLoad(source_11, coordinate, 0); }
        case 5: { return textureLoad(source_21, coordinate, 0); }
        case 6: { return textureLoad(source_02, coordinate, 0); }
        case 7: { return textureLoad(source_12, coordinate, 0); }
        default: { return textureLoad(source_22, coordinate, 0); }
    }
}

fn local_canvas_load(document_position: vec2<f32>) -> vec4<f32> {
    if any(document_position < vec2<f32>(0.0))
        || any(document_position >= render_target.document_extent.xy) {
        return vec4<f32>(0.0);
    }
    let relative = document_position - render_target.origin_extent.xy;
    if all(relative >= vec2<f32>(0.0)) && all(relative < vec2<f32>(256.0)) {
        return textureLoad(source_11, vec2<i32>(relative), 0);
    }
    let page_offset = vec2<i32>(floor(relative / 256.0));
    if any(page_offset < vec2<i32>(-1)) || any(page_offset > vec2<i32>(1)) {
        return vec4<f32>(0.0);
    }
    let local = vec2<i32>(floor(relative - vec2<f32>(page_offset) * 256.0));
    let coordinate = clamp(local, vec2<i32>(0), vec2<i32>(255));
    let index = (page_offset.y + 1) * 3 + page_offset.x + 1;
    return load_neighborhood(index, coordinate);
}

fn canvas_load(brush_position: vec2<f32>) -> vec4<f32> {
    return local_canvas_load(brush_position);
}

fn canvas_sample(brush_position: vec2<f32>) -> vec4<f32> {
    let document_position = brush_position;
    let base = floor(document_position - vec2<f32>(0.5)) + vec2<f32>(0.5);
    let fraction = clamp(document_position - base, vec2<f32>(0.0), vec2<f32>(1.0));
    let top = mix(
        local_canvas_load(base),
        local_canvas_load(base + vec2<f32>(1.0, 0.0)),
        fraction.x,
    );
    let bottom = mix(
        local_canvas_load(base + vec2<f32>(0.0, 1.0)),
        local_canvas_load(base + vec2<f32>(1.0, 1.0)),
        fraction.x,
    );
    return mix(top, bottom, fraction.y);
}

fn mix_color(a: vec3<f32>, b: vec3<f32>, amount: f32) -> vec3<f32> {
    if amount==0. || all(a==b) {return a;}
    if amount==1. {return b;}
    if PIGMENT {return paint_mix_working(a, b, amount);}
    let space = u32(style.render_mode.z);
    if space == MIX_OKLAB {
        return working_from_oklab(mix(working_to_oklab(a), working_to_oklab(b), amount));
    }
    if space == MIX_CLASSIC {
        return sdr_decode(mix(sdr_encode(a, WORKING_SPACE), sdr_encode(b, WORKING_SPACE), amount), WORKING_SPACE);
    }
    return working_mix(a, b, amount);
}

const GOLDEN_ANGLE: f32 = 2.39996323;

fn to_mix_space(color: vec3<f32>) -> vec3<f32> {
    if PIGMENT { return color; }
    let space = u32(style.render_mode.z);
    if space == MIX_OKLAB { return working_to_oklab(color); }
    if space == MIX_CLASSIC { return sdr_encode(color, WORKING_SPACE); }
    return color;
}

fn from_mix_space(value: vec3<f32>) -> vec3<f32> {
    if PIGMENT { return value; }
    let space = u32(style.render_mode.z);
    if space == MIX_OKLAB { return working_from_oklab(value); }
    if space == MIX_CLASSIC { return sdr_decode(value, WORKING_SPACE); }
    return value;
}

fn mix_space_tap(paint: vec4<f32>) -> vec4<f32> {
    if !working_has_color(paint.a) { return vec4<f32>(0.0); }
    if PIGMENT { return paint; }
    return vec4<f32>(to_mix_space(working_unassociate(paint)) * paint.a, paint.a);
}

fn vogel(index: u32, count: u32, rotation: f32, side: f32) -> vec2<f32> {
    let radius = sqrt((f32(index) + 0.5) / f32(count));
    let angle = side * f32(index) * GOLDEN_ANGLE + rotation;
    return vec2<f32>(cos(angle), sin(angle)) * radius;
}

fn page_copies() -> u32 {
    if !CONTACT_COPIES { return 1u; }
    return material_sources.header.z;
}

fn material_result(fragment_position:vec4<f32>)->MaterialOutput {
    let world=render_target.origin_extent.xy+fragment_position.xy;
    let first=select(style.operation.x,material_sources.header.x,DITHER_BLENDER);
    let count=select(style.operation.y,material_sources.header.y,DITHER_BLENDER);
    var result=smudge_fragment(fragment_position.xy,world,first,count);
    if style.color.a>0.5 && !DITHER_BLENDER {
        result=material_alpha_locked(result,canvas_load(world));
    }
    if !DITHER_BLENDER {
        result.color=working_clamp(result.color);
    }
    return result;
}

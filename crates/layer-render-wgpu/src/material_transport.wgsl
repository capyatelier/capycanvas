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

fn pickup_radius() -> f32 {
    return clamp(style.material_b.z, 0.0, 1.0) * 4.0;
}

fn pulled_position(world: vec2<f32>, dab: Dab) -> vec2<f32> {
    return world - dab.motion * clamp(dab.material.y, 0.0, 1.0);
}

fn contact_segment_progress(dab: Dab, world: vec2<f32>) -> f32 {
    let motion_squared = dot(dab.motion, dab.motion);
    if motion_squared <= 0.000001 {
        return 1.0;
    }
    let previous_center = dab.center - dab.motion;
    return clamp(dot(world - previous_center, dab.motion) / motion_squared, 0.0, 1.0);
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

fn resolve_mix_space(field: vec4<f32>) -> vec4<f32> {
    if !working_has_color(field.a) { return vec4<f32>(0.0); }
    let alpha = min(field.a, 1.0);
    return vec4<f32>(from_mix_space(field.rgb / field.a) * alpha, alpha);
}

fn paint_share(incoming: f32, kept: f32) -> f32 {
    return working_ratio(incoming, incoming + kept);
}

fn vogel(index: u32, count: u32, rotation: f32) -> vec2<f32> {
    let radius = sqrt((f32(index) + 0.5) / f32(count));
    let angle = f32(index) * GOLDEN_ANGLE + rotation;
    return vec2<f32>(cos(angle), sin(angle)) * radius;
}

fn random_unit(value: vec2<f32>) -> f32 {
    return fract(sin(dot(value, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

fn wet_average() -> f32 {
    return clamp(style.deformation.w, 0.0, 1.0);
}

fn reservoir_load(dab: Dab, world: vec2<f32>) -> vec4<f32> {
    let delta = world - dab.center;
    let local = rotate(delta, dab.rotation.x, -dab.rotation.y)
        / max(dab.radii, vec2<f32>(0.005));
    let size = vec2<i32>(textureDimensions(reservoir_texture));
    let coordinate = clamp(
        vec2<i32>(floor((local * 0.5 + vec2<f32>(0.5)) * vec2<f32>(size))),
        vec2<i32>(0),
        size - vec2<i32>(1),
    );
    return textureLoad(reservoir_texture, coordinate, 0);
}

fn wet_fragment(
    fragment_position: vec2<f32>,
    world: vec2<f32>,
    first: u32,
    count: u32,
) -> MaterialOutput {
    let original = working_clamp(canvas_load(world));
    let state_coordinate = clamp(
        vec2<i32>(floor(fragment_position)),
        vec2<i32>(0),
        vec2<i32>(255),
    );
    var stroke_coverage = dry_coverage(state_coordinate);
    if style.canvas_opacity.w > 0.5 {
        stroke_coverage = 0.0;
    }
    var batch_color = vec3<f32>(0.0);
    var batch_alpha = 0.0;
    let average = wet_average();
    let pure_blend = style.material_a.x <= 0.0 && style.deformation.z <= 0.0;
    var replaced = original;
    let field = contact_field(world);
    for (var offset = 0u; offset < count; offset += 1u) {
        let dab = dabs[first + offset];
        var contact_dab = dab;
        var contact_progress = 1.0;
        if contact_uniform() {
            contact_progress = contact_segment_progress(dab, world);
            contact_dab.center = dab.center - dab.motion * (1.0 - contact_progress);
        }
        let coverage = contact_coverage_field(contact_dab, world, field);
        if coverage <= 0.0 { continue; }
        let wet_jitter = mix(1.0, random_unit(world + dab.center), style.material_b.w);
        var carried = reservoir_load(contact_dab, world);
        if style.canvas_opacity.w > 0.5 {
            carried = vec4<f32>(dab.color.rgb, style.material_a.x * dab.material.z);
        }
        let pickup = pulled_pickup(fragment_position, world, dab, offset);
        let empty_color = select(dab.color.rgb, carried.rgb, working_has_color(carried.a));
        let pickup_color = select(
            empty_color,
            working_unassociate(pickup),
            working_has_color(pickup.a),
        );
        let carried_weight = max(carried.a * (1.0 - style.material_a.w), select(0.0, wet_average(), working_has_color(carried.a)));
        let pickup_weight = pickup.a * (1.0 - carried_weight);
        let paint_color = mix_color(pickup_color, empty_color, paint_share(carried_weight, pickup_weight));
        let available_material = max(
            pickup.a,
            carried.a * (1.0 - style.material_a.w * 0.5),
        );
        var source_alpha = clamp(
            coverage * dab.flow * dab.color.a * style.material_a.y
                * style.material_b.x * dab.material.z * wet_jitter * available_material,
            0.0,
            1.0,
        );
        if contact_uniform() || style.canvas_opacity.z < 1.0 {
            let next_coverage = stroke_coverage + (1.0 - stroke_coverage) * source_alpha;
            source_alpha = stroke_increment(stroke_coverage, next_coverage);
            stroke_coverage = next_coverage;
        }
        batch_color = batch_color * (1.0 - source_alpha) + deposit_color(paint_color) * source_alpha;
        batch_alpha = source_alpha + batch_alpha * (1.0 - source_alpha);
        if (average > 0.0 || pure_blend) && working_has_color(available_material) {
            let weight = clamp(working_ratio(source_alpha, available_material), 0.0, 1.0);
            let laid = select(available_material, carried.a, average > 0.0);
            let pigment = select(paint_color, carried.rgb, average > 0.0);
            let alpha = replaced.a + max(laid - replaced.a, 0.0) * weight;
            let kept = select(pigment, working_unassociate(replaced), working_has_color(replaced.a));
            let color = mix_color(kept, pigment, working_ratio(weight * laid, alpha));
            replaced = vec4<f32>(color * alpha, alpha);
        }
    }
    var result = original;
    if style.operation.w != 0u {
        result *= 1.0 - batch_alpha;
    } else if working_has_color(batch_alpha) {
        result = stored_paint(source_over(deposit_paint(original), batch_color / batch_alpha, batch_alpha));
    }
    if (average > 0.0 || pure_blend) && style.operation.w == 0u {
        result = mix(result, replaced, select(average, 1.0, pure_blend));
    }
    return MaterialOutput(
        result,
        vec4<f32>(stroke_coverage, 0.0, 0.0, 1.0),
        vec4<f32>(0.0),
    );
}

fn material_result(fragment_position:vec4<f32>)->MaterialOutput {
    let world=render_target.origin_extent.xy+fragment_position.xy;
    let first=select(style.operation.x,material_sources.header.x,DITHER_BLENDER);
    let count=select(style.operation.y,material_sources.header.y,DITHER_BLENDER);
    var result=operation_fragment(fragment_position.xy,world,first,count);
    if style.color.a>0.5 && !DITHER_BLENDER {
        result=material_alpha_locked(result,canvas_load(world));
    }
    if !DITHER_BLENDER {
        result.color=layer_color(result.color,WORKING_LUMA,style.color_mode.x,style.color_mode.y);
        result.color=working_clamp(result.color);
    }
    return result;
}

fn second_tone(c: vec3<f32>, u: f32) -> vec3<f32> {
    if u == 0.0 {
        return c;
    }
    let encoded = sdr_encode(c, WORKING_SPACE);
    return sdr_decode(encoded * (1.0 - abs(u)) + vec3<f32>(max(u, 0.0)), WORKING_SPACE);
}

fn second_relief(slope: vec2<f32>, dir: vec2<f32>, k: f32, gloss: bool) -> f32 {
    let l = normalize(vec3<f32>(dir, 1.0));
    let n = normalize(vec3<f32>(-slope, 1.0));
    var d = dot(n, l) - l.z;
    if gloss {
        let b = normalize(l + vec3<f32>(0.0, 0.0, 1.0));
        d += shine(max(dot(n, b), 0.0)) - shine(b.z);
    }
    return clamp(k * d, -1.0, 1.0);
}

fn shine(x: f32) -> f32 {
    let x2 = x * x;
    let x4 = x2 * x2;
    let x8 = x4 * x4;
    let x16 = x8 * x8;
    return x16 * x16;
}

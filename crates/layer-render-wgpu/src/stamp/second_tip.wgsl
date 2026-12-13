fn second_coverage(p: f32, s: f32, role: i32, k: f32) -> f32 {
    if role == 1 {
        return p * (1.0 - k + k * s);
    }
    return mix(p, min(min(p, s), saturate(3.0 * p + s - 1.0)), k);
}

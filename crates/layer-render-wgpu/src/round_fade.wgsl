fn round_fade(rise: f32, edge_pixels: f32) -> f32 {
    let fall = 1.0 - rise;
    let bell = (exp2(-3.2461 * fall * fall) - 0.1053992) / 0.8946008;
    return mix(rise, bell, clamp(edge_pixels - 1.0, 0.0, 1.0));
}

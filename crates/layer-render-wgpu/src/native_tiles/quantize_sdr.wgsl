fn sdr_boundary(code: u32, scale: u32) -> f32 {
    return transfer[code * scale + (scale - 1u) / 2u].y;
}

fn sdr_bracket(value: f32, code: u32, maximum: u32, scale: u32) -> bool {
    if code > 0u && value < sdr_boundary(code - 1u, scale) {
        return false;
    }
    if code >= maximum {
        return true;
    }
    return value < sdr_boundary(code, scale);
}

fn quantize_sdr(value: f32, maximum: u32, scale: u32, curve: u32) -> u32 {
    if value == 0.0 {
        return 0u;
    }
    if value == 1.0 {
        return maximum;
    }
    var code = u32(floor(clamp(sdr_encode_component(value, curve), 0.0, 1.0) * f32(maximum) + 0.5));
    for (var step = 0u; step < 2u; step += 1u) {
        if sdr_bracket(value, code, maximum, scale) {
            return code;
        }
        if code > 0u && value < sdr_boundary(code - 1u, scale) {
            code -= 1u;
        } else {
            code += 1u;
        }
    }
    if sdr_bracket(value, code, maximum, scale) {
        return code;
    }
    var low = 0u;
    var high = maximum;
    for (var step = 0u; step < 16u && low < high; step += 1u) {
        let mid = (low + high) / 2u;
        if value >= sdr_boundary(mid, scale) {
            low = mid + 1u;
        } else {
            high = mid;
        }
    }
    return low;
}

fn queries_unused(q0: u32, wh: u32, dims: u32, windows: u32, w_pad: u32) -> bool {
    let lim = vec2<u32>(dims & 65535u, dims >> 16u);
    let win = windows & 65535u;
    let window = wh / (windows >> 16u);
    let across = w_pad / win;
    let origin = vec2<u32>(window % across, window / across) * win;
    for (var q = q0; q < min(q0 + 4u, win * win); q = q + 1u) {
        if all(origin + vec2<u32>(q % win, q / win) < lim) {
            return false;
        }
    }
    return true;
}

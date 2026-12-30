fn queries_unused(q0: u32, wh: u32, grid: u32, windows: u32) -> bool {
    let side = grid & 65535u;
    let win = windows & 65535u;
    let window = wh / (windows >> 16u);
    let across = (grid >> 16u) / win;
    let origin = vec2<u32>(window % across, window / across) * win;
    for (var q = q0; q < min(q0 + 4u, win * win); q = q + 1u) {
        if all(origin + vec2<u32>(q % win, q / win) < vec2<u32>(side)) {
            return false;
        }
    }
    return true;
}

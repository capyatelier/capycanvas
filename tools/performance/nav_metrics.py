#!/usr/bin/env python3
"""Canvas frame pacing and view jitter for the navigation steps of a bench_gtk.py run.

  tools/performance/nav_metrics.py ~/capy-bench/runs/RUN

Intervals are between the canvas frames presented from the first to the last
frame whose view moved inside a gesture's motion window. Stalls count intervals
over two 120 Hz frames. Jitter follows the four surface
corners through each presented view matrix: per frame, the change of their
velocity in pixels per refresh period; p95 and RMS. Repeats count presented
frames whose view did not move while the gesture did. Pass 1 is cold and left out.
"""

import glob
import json
import math
import sys

from pen_metrics import PERIOD_MS, pct

STEPS = ("nav.", "heavy.pinch", "vector.pan")


def inverse_of(matrix):
    a, b, c, d, e, f = matrix
    det = a * d - b * c
    return lambda x, y: ((d * (x - e) - c * (y - f)) / det, (a * (y - f) - b * (x - e)) / det)


def apply(matrix, point):
    a, b, c, d, e, f = matrix
    return a * point[0] + c * point[1] + e, b * point[0] + d * point[1] + f


def step_metrics(step, frames, extent):
    intervals, jitter, repeats = [], [], 0
    for window in step.get("motion") or []:
        shown = [(p, m) for p, m in frames if window["begin_ns"] <= p <= window["end_ns"]]
        moved = [i for i in range(1, len(shown)) if shown[i][1] != shown[i - 1][1]]
        shown = shown[moved[0]:moved[-1] + 1] if moved else []
        intervals += [(b[0] - a[0]) / 1e6 for a, b in zip(shown, shown[1:])]
        viewed = [(p, m) for p, m in shown if m]
        if len(viewed) < 3:
            continue
        inverse = inverse_of(viewed[0][1])
        anchors = [inverse(x, y) for x in (0, extent[0]) for y in (0, extent[1])]
        tracks = [(p, [apply(m, q) for q in anchors]) for p, m in viewed]
        velocity = []
        for (p0, a), (p1, b) in zip(tracks, tracks[1:]):
            periods = max(1, round((p1 - p0) / 1e6 / PERIOD_MS))
            velocity.append([((bx - ax) / periods, (by - ay) / periods) for (ax, ay), (bx, by) in zip(a, b)])
            repeats += all(math.isclose(ax, bx, abs_tol=1e-3) and math.isclose(ay, by, abs_tol=1e-3) for (ax, ay), (bx, by) in zip(a, b))
        jitter += [sum(math.hypot(u[0] - v[0], u[1] - v[1]) for u, v in zip(prev, cur)) / len(cur)
                   for prev, cur in zip(velocity, velocity[1:])]
    return intervals, jitter, repeats


def run(run_dir):
    rows = {}
    for path in sorted(glob.glob(f"{run_dir}/gtk/*/pass-*/journey.json")):
        label = path.split("/")[-3]
        number = int(path.split("/")[-2].split("-")[1])
        journey = json.load(open(path))
        frames = [(row[0], row[2] if len(row) > 2 else None) for row in journey.get("canvas_frames", [])]
        for step in journey.get("steps", []):
            if not step["id"].startswith(STEPS) or step.get("status") != "ok":
                continue
            extent = (step.get("extra", {}).get("camera") or {}).get("viewport") or [0, 0, 1600, 1000]
            intervals, jitter, repeats = step_metrics(step, frames, extent[-2:])
            rows.setdefault((label, step["id"]), []).append((number, intervals, jitter, repeats, step.get("extra", {}).get("ui_presents_during_gesture")))
    for (label, step_id), passes in sorted(rows.items()):
        warm = [p for p in passes if p[0] > 1]
        intervals = [v for p in warm for v in p[1]]
        jitter = [v for p in warm for v in p[2]]
        rms = math.sqrt(sum(v * v for v in jitter) / len(jitter)) if jitter else float("nan")
        print(f"{label:22} {step_id:12} warm_passes={len(warm)} frames={len(intervals)} "
              f"int_p50={pct(intervals, .5):.2f} p95={pct(intervals, .95):.2f} p99={pct(intervals, .99):.2f} "
              f"stalls_over_2P_per_pass={[sum(v > 2 * PERIOD_MS for v in p[1]) for p in warm]} "
              f"jitter_p50={pct(jitter, .5):.2f} p95={pct(jitter, .95):.2f} rms={rms:.2f} "
              f"repeats_per_pass={[p[3] for p in warm]} ui_presents_per_pass={[p[4] for p in warm]}")


if __name__ == "__main__":
    run(sys.argv[1])

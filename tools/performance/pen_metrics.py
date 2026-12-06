#!/usr/bin/env python3
"""Per-sample pen latency and canvas frame gaps for the draw steps of a bench_gtk.py run.

  tools/performance/pen_metrics.py ~/capy-bench/runs/RUN

Latency is pen sample to the first canvas frame presented after it; gaps are the
intervals between canvas frames shown while the pen is down. Pass 1 is cold and
left out. Stalls count gaps over two 120 Hz frames.
"""

import bisect
import glob
import json
import sys

PERIOD_MS = 1000 / 120


def pct(values, q):
    values = sorted(values)
    return values[min(len(values) - 1, round((len(values) - 1) * q))] if values else float("nan")


def step_metrics(step, frames):
    samples = sorted(step.get("extra", {}).get("samples_ns", []))
    contacts = step.get("contacts") or []
    queued = sorted((q, p) for p, q in frames if q is not None)
    queued_ns = [q for q, _ in queued]
    lat, gaps = [], []
    for c in contacts:
        down, up = c["down_ns"], c["up_ns"]
        for s in samples:
            if down <= s <= up:
                i = bisect.bisect_left(queued_ns, s)
                presented = [p for _, p in queued[i:i + 8] if p >= s]
                if presented:
                    lat.append((min(presented) - s) / 1e6)
        shown = sorted(p for p, _ in frames if down <= p <= up)
        gaps += [(b - a) / 1e6 for a, b in zip(shown, shown[1:])]
    return lat, gaps


def run(run_dir):
    rows = {}
    for path in sorted(glob.glob(f"{run_dir}/gtk/*/pass-*/journey.json")):
        label = path.split("/")[-3]
        number = int(path.split("/")[-2].split("-")[1])
        journey = json.load(open(path))
        frames = [(row[0], row[1]) for row in journey.get("canvas_frames", [])]
        for step in journey.get("steps", []):
            if not step["id"].startswith("draw") or step.get("status") != "ok":
                continue
            lat, gaps = step_metrics(step, frames)
            extra = step.get("extra", {})
            rows.setdefault((label, step["id"]), []).append((number, lat, gaps, extra.get("ui_presents_during_stroke"), extra.get("ui_changes")))
    for (label, step_id), passes in sorted(rows.items()):
        warm = [p for p in passes if p[0] > 1]
        lat = [v for _, l, _, _, _ in warm for v in l]
        gaps = [v for _, _, g, _, _ in warm for v in g]
        per_pass_max = [max(g) if g else float("nan") for _, _, g, _, _ in warm]
        stalls = [sum(v > 2 * PERIOD_MS for v in g) for _, _, g, _, _ in warm]
        print(f"{label:22} {step_id:15} warm_passes={len(warm)} samples={len(lat)} "
              f"lat_p50={pct(lat, .5):.2f} p95={pct(lat, .95):.2f} p99={pct(lat, .99):.2f} max={max(lat, default=float('nan')):.2f} "
              f"gap_p50={pct(gaps, .5):.2f} gap_max_per_pass={[round(m, 1) for m in per_pass_max]} "
              f"stalls_over_2P_per_pass={stalls} ui_presents_per_pass={[p[3] for p in warm]} ui_changes_per_pass={[p[4] for p in warm]}")


if __name__ == "__main__":
    run(sys.argv[1])

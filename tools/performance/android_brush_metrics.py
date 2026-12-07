"""Account for completed, nonempty canvas updates inside the input window."""
import math
import bisect


def quantile(values, q):
    values = sorted(values)
    return values[max(0, math.ceil(len(values) * q) - 1)] if values else None


def input_completions(report, processed_timestamps=None):
    if processed_timestamps is None:
        events = [dict(zip(report["input_fields"], row)) for row in report["inputs"]]
        processed_timestamps = sorted(event["event_ns"] for event in events if event["phase"] in (1, 2))
    processed = processed_timestamps
    motion = report["motion"]
    intervals = motion.get("active_intervals_ns", [[motion["begin_ns"], motion["end_ns"]]])
    last_input = -1
    last_raster = int(report["renderer_before"]["frames"])
    completed = [[] for _ in intervals]
    for row in report["completions"]:
        _, queued, done, raster, consumed = row[:5]
        if raster <= last_raster:
            continue
        last_raster = raster
        current = bisect.bisect_right(processed, consumed) - 1
        if current <= last_input:
            continue
        last_input = current
        for index, (begin, end) in enumerate(intervals):
            if begin <= processed[current] <= queued < done < end:
                completed[index].append(row)
                break
    return completed


def completion_window(report):
    begin, end = report["motion"]["begin_ns"], report["motion"]["end_ns"]
    seconds = (end - begin) / 1e9
    intervals = report["motion"].get("active_intervals_ns", [[begin, end]])
    active_seconds = sum(b - a for a, b in intervals) / 1e9
    before, after = report["display_before"], report["display_after_input"]
    snapshot_submitted = after["submitted_frames"] - before["submitted_frames"]
    snapshot_completed = after["completed_frames"] - before["completed_frames"]
    result = {"input_seconds": seconds,
              "snapshot_submitted_per_s": snapshot_submitted / seconds,
              "snapshot_completed_per_s": snapshot_completed / seconds,
              "snapshot_pending": after["submitted_frames"] - after["completed_frames"]}
    last_raster = int(report["renderer_before"]["frames"])
    submitted = completed = empty = pending = 0
    last_completed = {}
    gaps = []
    for row in report["completions"]:
        _, queued_ns, done_ns, raster = row[:4]
        changed = raster > last_raster
        last_raster = max(last_raster, raster)
        interval_end = next((b for a, b in intervals if a <= queued_ns < b), None)
        if interval_end is None:
            continue
        if not changed:
            empty += 1
            continue
        submitted += 1
        if done_ns < interval_end:
            completed += 1
            if interval_end in last_completed:
                gaps.append((done_ns - last_completed[interval_end]) / 1e6)
            last_completed[interval_end] = done_ns
        else:
            pending += 1
    return dict(result, accounting="active-input-intervals-nonempty" if "active_intervals_ns" in report["motion"] else "input-window-nonempty",
                active_input_seconds=active_seconds,
                submitted=submitted, completed=completed, pending_at_input_end=pending,
                empty_updates=empty, submitted_per_s=submitted / active_seconds,
                completed_per_s=completed / active_seconds, completion_gaps_ms=gaps)

"""Read capy-brush-bench/2 results and score the brush sweep."""
import csv
import json
import math
import statistics
from bisect import bisect_left
from collections import Counter, defaultdict
from itertools import chain
from pathlib import Path

from bench_analyze import TIER_RATES, meets, quantile
from brush_bench_plan import APPLE_PRODUCTS, validate_plan

SCHEMA = "capy-brush-bench/2"
LEGACY_SCHEMA = "capy-brush-bench/1"
WEB_PROFILES = ("dev-perf", "release")
WEB_APP_ID = "art.capycanvas.web"
FILES = ("meta.json", "frames.csv", "samples.csv", "events.jsonl", "done.json")
NS_MS = 1_000_000
QUIET_NS = 2_000_000_000
MAX_SPREAD = .05
MIN_MOVING_NS = 2_000_000_000
INVALID_EVENTS = {"device_lost", "error", "overflow", "late_callbacks", "input_mismatch",
                  "refusal", "size_mismatch", "forwarded_launch", "host_error", "owner_stalled", "setup", "memory_refusal",
                  "quiet_timeout", "check_timeout", "missing_callbacks", "callback_timeout", "drain_timeout"}
LEGACY_FRAME_INT = ("repeat", "present_id", "frame", "ink_through_ns", "submit_ns", "gpu_done_ns", "shown_ns",
                    "dabs", "paint_pages", "preview_pages", "composited_px", "passes", "tile_misses", "resident_pages")
FRAME_INT = (*LEGACY_FRAME_INT, "handoff_ns", "canvas_update", "final_stroke", "ink_from_ns")
LEGACY_FRAME_FLOAT = ("cpu_owner_ms", "cpu_engine_ms", "cpu_render_ms", "cpu_total_ms", "gpu_ms")
FRAME_FLOAT = ("owner_ms", "engine_ms", "render_cpu_ms", "gpu_ms")
LEGACY_FRAME_TEXT = ("run", "status", "stroke", "shown_status", "phases")
FRAME_TEXT = LEGACY_FRAME_TEXT
SAMPLE_INT = ("repeat", "index", "time_ns", "deadline_ns", "sent_ns")
SAMPLE_FLOAT = ("x", "y", "pressure", "altitude_deg", "azimuth_deg")
SAMPLE_TEXT = ("run", "gesture", "contact", "phase")
METRICS = ("fresh_per_s", "gap_p99_ms", "first_ink_ms", "stalls", "lag_p95_ms", "finish_ms", "next_ink_ms")
PREVIEW_BIASED_METRICS = ("lag_p95_ms", "fresh_per_s", "gap_p99_ms")
PRIME = {"prime", "priming", "warmup"}


def numeric(value, convert):
    if value in (None, "", "null"):
        return None
    number = convert(value)
    if not math.isfinite(number):
        raise ValueError(f"Non-finite numeric field {value}")
    return number


def csv_rows(path, text_fields, integers, floats, allow_empty=False, optional=()):
    with path.open(newline="", encoding="utf-8-sig") as stream:
        reader = csv.DictReader(stream)
        required = tuple(key for key in (*text_fields, *integers, *floats)
                         if key not in optional or key in (reader.fieldnames or ()))
        if reader.fieldnames is None and allow_empty:
            return []
        if missing := set(required) - set(reader.fieldnames or ()):
            raise ValueError(f"{path.name} missing {', '.join(sorted(missing))}")
        rows = []
        for row in reader:
            if all(row.get(key) == key for key in reader.fieldnames):
                raise ValueError(f"Repeated header in {path.name}: {reader.line_num}")
            if None in row or any(row[key] is None for key in required):
                raise ValueError(f"Incomplete row in {path.name}: {reader.line_num}")
            row.update({key: numeric(row.get(key), int) for key in integers})
            row.update({key: numeric(row[key], float) for key in floats})
            rows.append(row)
    return rows


def read_completion(directory):
    done = json.loads((directory / "done.json").read_text())
    if done.get("refusal"):
        reason = f"Producer refused launch: {done['refusal']}"
        if done.get("error"):
            reason += f" ({done['error']})"
        raise ValueError(reason)
    if done.get("error"):
        raise ValueError(f"Producer result write failed: {done['error']}")
    return done


def read_results(directory):
    directory = Path(directory)
    done = read_completion(directory) if (directory / "done.json").is_file() else None
    if missing := [name for name in FILES if not (directory / name).is_file()]:
        raise ValueError(f"{directory} missing {', '.join(missing)}")
    meta = json.loads((directory / "meta.json").read_text())
    if meta.get("schema") not in (SCHEMA, LEGACY_SCHEMA) or meta.get("clock") != "monotonic_ns":
        raise ValueError(f"Unsupported results schema or clock in {directory}")
    legacy = meta["schema"] == LEGACY_SCHEMA
    frames = csv_rows(directory / "frames.csv", LEGACY_FRAME_TEXT if legacy else FRAME_TEXT,
                      LEGACY_FRAME_INT if legacy else FRAME_INT, LEGACY_FRAME_FLOAT if legacy else FRAME_FLOAT,
                      allow_empty=done.get("valid") is False and done.get("frames") == 0,
                      optional=("ink_from_ns",))
    if legacy:
        raise ValueError("Schema v1 lacks canvas_update and final_stroke; cannot score this result")
    if any(row["status"] == "unpainted" and row["ink_from_ns"] is None for row in frames):
        raise ValueError("frames.csv unpainted row missing ink_from_ns")
    samples = csv_rows(directory / "samples.csv", SAMPLE_TEXT, SAMPLE_INT, SAMPLE_FLOAT,
                       allow_empty=done.get("valid") is False and done.get("samples") == 0)
    events = [json.loads(line) for line in (directory / "events.jsonl").read_text().splitlines() if line.strip()]
    run_names = {int(record["index"]): str(record["run"]) for record in meta.get("runs", [])}
    for row in chain(frames, samples, events):
        identifier = row.get("run")
        if identifier is None:
            row["run"] = None
        elif str(identifier).isdigit() and int(identifier) in run_names:
            row["run"] = run_names[int(identifier)]
        else:
            row["run"] = str(identifier)
        if row.get("repeat") is not None:
            row["repeat"] = int(row["repeat"])
    return meta, frames, samples, events, done


def group(rows, *keys):
    groups = defaultdict(list)
    for row in rows:
        groups[tuple(row[key] for key in keys)].append(row)
    return groups


def thermal(value):
    if isinstance(value, dict):
        value = value.get("status")
    return "unknown" if value is None or str(value).lower() == "unknown" else str(value).lower()


def measured_refresh(value):
    if isinstance(value, (int, float)) and math.isfinite(value) and value > 0:
        return float(value)
    return None


def refresh_of(meta):
    device = meta["device"]
    start = device.get("refresh_hz_start", meta.get("refresh_hz_start", device.get("refresh_hz")))
    end = device.get("refresh_hz_end", meta.get("refresh_hz_end", start))
    return measured_refresh(start), measured_refresh(end)


def meta_issues(meta, done, frames, samples, events):
    issues = []
    build, device = meta.get("build", {}), meta.get("device", {})
    profiles = WEB_PROFILES if device.get("platform") == "web" else ("release",)
    if build.get("profile") not in profiles or not build.get("commit") or "bench" not in build.get("features", []):
        issues.append("Build must identify its commit and optimized release profile")
    if device.get("platform") == "web" and build.get("app_id") != WEB_APP_ID:
        issues.append(f"Web build must identify {WEB_APP_ID}")
    adapter = device.get("adapter")
    name = adapter.get("name") if isinstance(adapter, dict) else None
    adapter_name = name.lower() if isinstance(name, str) else ""
    if not adapter_name or any(software in adapter_name for software in ("llvmpipe", "swiftshader", "software", "warp", "softpipe")):
        issues.append("Hardware GPU not established")
    present_ids = [row["present_id"] for row in frames]
    if None in present_ids or len(set(present_ids)) != len(present_ids):
        issues.append("Missing or duplicate present ID across the collection")
    if done.get("frames") != len(frames) or done.get("samples") != len(samples):
        issues.append("Result counts differ from done.json")
    if done.get("runs") != len(meta.get("runs", [])):
        issues.append("Recorded run count differs from done.json")
    if (done.get("valid") is not True and not any(event["kind"] in INVALID_EVENTS for event in events)
            and not any(record.get("valid") is False for record in meta.get("runs", []))):
        end = next((index for index in range(len(events) - 1, -1, -1)
                    if events[index]["kind"] == "bench_end" and events[index].get("detail") == {"valid": False}), None)
        failure = next((event for event in reversed(events[:end]) if event["kind"] != "thermal"), None) if end is not None else None
        if failure is not None and failure.get("run") is None and failure["kind"] != "bench_begin":
            issues.append(f"Producer collection failed: {failure['kind']}: {failure.get('detail')}")
        else:
            issues.append("Producer marked collection invalid without a failure event")
    return issues


def sweep_targets(tier, refresh):
    rate = min(TIER_RATES[tier], refresh)
    budget = 1000 / rate
    return {
        "fresh_per_s": rate, "gap_p99_ms": round(2 * budget, 1),
        "first_ink_ms": round(2 * budget), "stalls": 0,
        "lag_p95_ms": round(3 * budget), "finish_ms": {"low": 250, "mid": 150, "high": 100, "top": 100}[tier],
        "next_ink_ms": round(2 * budget),
    }


def observation_source(frames):
    presented = [row for row in frames if row["status"] == "presented"]
    counts = Counter(row["status"] for row in frames)
    confirmed = sum(row["shown_status"] == "confirmed" and (row["shown_ns"] or 0) > 0 for row in presented)
    coverage = confirmed / len(presented) if presented else 0
    counts.update(confirmed=confirmed, inferred=sum(row["shown_status"] == "inferred" for row in presented),
                  done=sum((row["gpu_done_ns"] or 0) > 0 for row in presented),
                  missing_shown=sum(row["shown_status"] == "missing" for row in frames))
    return ("shown" if coverage >= .99 else "gpu_done"), dict(counts, confirmed_fraction=coverage)


def observation_rows(frames, source):
    issues = []
    observations = []
    seen = set()
    for row in frames:
        if row["present_id"] is None or row["present_id"] in seen:
            issues.append("Missing or duplicate present ID")
        seen.add(row["present_id"])
        if row["status"] not in ("presented", "failed", "discarded", "settled", "unpainted"):
            issues.append(f"Unknown presentation status: {row['status']}")
        if row["status"] != "unpainted" and row["ink_from_ns"] is not None:
            issues.append("ink_from_ns is only valid on unpainted rows")
        if row["shown_status"] == "missing":
            issues.append("Missing shown presentation callback")
        elif row["shown_status"] not in ("confirmed", "inferred", "none"):
            issues.append(f"Unknown shown status: {row['shown_status']}")
        if row["status"] in ("settled", "unpainted"):
            if row["canvas_update"] != 0 or not row["submit_ns"]:
                issues.append(f"Invalid {row['status']} receipt")
                continue
            if row["status"] == "unpainted":
                if (row["stroke"] in ("", "0") or not row["ink_through_ns"] or row["final_stroke"] is not None
                        or not 0 < row["ink_from_ns"] <= row["ink_through_ns"]):
                    issues.append("Invalid unpainted tail receipt")
                continue
            if row["final_stroke"] is None:
                continue
            observations.append(dict(row, t_ns=row["submit_ns"]))
            continue
        if row["status"] != "presented":
            continue
        if row["shown_status"] == "confirmed" and not row["shown_ns"]:
            issues.append("Confirmed presentation missing shown timestamp")
        if not row["gpu_done_ns"]:
            issues.append("Presented submission missing GPU-done callback")
        if not row["submit_ns"] or not row["handoff_ns"]:
            issues.append("Presented submission missing submit or handoff timestamp")
        elif row["handoff_ns"] < row["submit_ns"]:
            issues.append("Handoff timestamp precedes submission")
        if row["submit_ns"] and ((row["gpu_done_ns"] and row["gpu_done_ns"] < row["submit_ns"])
                or (row["shown_status"] == "confirmed" and row["shown_ns"] and row["shown_ns"] < row["submit_ns"])):
            issues.append("Publication timestamp precedes submission")
        if row["canvas_update"] not in (0, 1):
            issues.append("Invalid canvas_update indicator")
            continue
        if not row["canvas_update"] and not row["final_stroke"]:
            continue
        if row["canvas_update"] and row["stroke"] in ("", "0"):
            issues.append("Canvas publication missing stroke ID")
            continue
        time_ns = row["gpu_done_ns"] if source == "gpu_done" else row["shown_ns"] if row["shown_status"] == "confirmed" else None
        if time_ns is None or time_ns <= 0:
            continue
        if row["submit_ns"] and time_ns < row["submit_ns"]:
            issues.append("Publication timestamp precedes submission")
            continue
        observations.append(dict(row, t_ns=time_ns))
    return sorted(observations, key=lambda row: (row["t_ns"], row["present_id"] or 0)), sorted(set(issues))


def fresh_updates(rows):
    watermark = 0
    result = []
    for row in rows:
        if row["canvas_update"] and (row["ink_through_ns"] or 0) > watermark:
            result.append(row)
            watermark = row["ink_through_ns"]
    return result


def contact_samples(samples):
    issues = []
    result = []
    for (contact,), rows in group(samples, "contact").items():
        if any(row["index"] is None or row["time_ns"] is None or row["deadline_ns"] is None or row["sent_ns"] is None
               or any(row[key] is None for key in SAMPLE_FLOAT) for row in rows):
            issues.append(f"Contact {contact} has incomplete input records")
            continue
        rows = sorted(rows, key=lambda row: row["index"])
        indices = [row["index"] for row in rows]
        if (len(rows) < 2 or rows[0]["phase"] != "down" or rows[-1]["phase"] != "up"
                or any(row["phase"] != "move" for row in rows[1:-1])
                or indices != list(range(indices[0], indices[0] + len(indices)))
                or any(a["time_ns"] >= b["time_ns"] or a["sent_ns"] > b["sent_ns"] for a, b in zip(rows, rows[1:]))):
            issues.append(f"Contact {contact} has invalid sample indices, times or phases")
            continue
        result.append(rows)
    result.sort(key=lambda rows: rows[0]["time_ns"])
    if any(a[-1]["time_ns"] > b[0]["time_ns"] for a, b in zip(result, result[1:])):
        issues.append("Planned contacts overlap")
    return result, issues


def sender_timing(samples):
    batches = defaultdict(set)
    issues = []
    for row in samples:
        if row["deadline_ns"] is None or row["sent_ns"] is None or row["time_ns"] is None:
            continue
        if row["time_ns"] > row["deadline_ns"]:
            issues.append("Sample scheduled after its batch deadline")
        batches[row["deadline_ns"]].add(row["sent_ns"])
    if not batches:
        return {"batches": 0, "late": 0, "early": 0}, issues + ["No sender batch deadlines"]
    if any(len(times) != 1 for times in batches.values()):
        issues.append("Batch deadline has multiple send times")
    late = sum(max(times) - deadline > 2 * NS_MS for deadline, times in batches.items())
    early = sum(min(times) < deadline for deadline, times in batches.items())
    if late / len(batches) > .01:
        issues.append(f"Sender late in {late}/{len(batches)} batches (>1%)")
    if early:
        issues.append(f"Sender preceded the deadline in {early} batches")
    return {"batches": len(batches), "late": late, "early": early}, sorted(set(issues))


def accounting(contacts, events):
    ends = [event for event in events if event["kind"] == "contact_end"]
    issues, by_contact = [], {}
    for event in ends:
        detail = event.get("detail")
        required = {"contact", "stroke", "input_events_delta", "committed_strokes_delta", "refusal",
                    "admission", "memory_refusals"}
        if not isinstance(detail, dict) or not required <= detail.keys():
            issues.append("contact_end is missing its stroke or input accounting fields")
            continue
        contact = str(detail["contact"])
        if contact in by_contact:
            issues.append(f"Duplicate contact_end for contact {contact}")
        by_contact[contact] = detail
    if len(ends) != len(contacts):
        issues.append(f"Expected {len(contacts)} accounted contact_end events, observed {len(ends)}")
    mapping = {}
    for rows in contacts:
        contact = rows[0]["contact"]
        detail = by_contact.get(contact)
        if detail is None:
            issues.append(f"Contact {contact} has no input accounting event")
            continue
        if detail["input_events_delta"] != len(rows):
            issues.append(f"Contact {contact}: {detail['input_events_delta']}/{len(rows)} delivered inputs")
        if detail["committed_strokes_delta"] != 1:
            issues.append(f"Contact {contact}: {detail['committed_strokes_delta']} committed strokes")
        if detail["admission"] not in ("admitted", "refused", "unknown"):
            issues.append(f"Contact {contact}: invalid admission {detail['admission']}")
        elif detail["admission"] != "admitted":
            issues.append(f"Contact {contact}: admission {detail['admission']}")
        if detail["memory_refusals"] is None:
            issues.append(f"Contact {contact}: memory refusal count unknown")
        elif detail["memory_refusals"] != 0:
            issues.append(f"Contact {contact}: memory refusals {detail['memory_refusals']}")
        if detail["refusal"] is not None:
            issues.append(f"Contact {contact}: stroke refusal {detail['refusal']}")
        if detail["stroke"] is None:
            issues.append(f"Contact {contact} has no stroke ID")
        elif detail["admission"] == "admitted" and detail["committed_strokes_delta"] == 1 and detail["refusal"] is None:
            mapping[contact] = str(detail["stroke"])
    if len(set(mapping.values())) != len(mapping):
        issues.append("One stroke is assigned to multiple contacts")
    return mapping, by_contact, issues


def validate_watermarks(contacts, frames, mapping):
    times = {mapping[rows[0]["contact"]]: {sample["time_ns"] for sample in rows if sample["phase"] != "up"}
             for rows in contacts if rows[0]["contact"] in mapping}
    earliest = min((sample["time_ns"] for rows in contacts for sample in rows), default=None)
    issues = []
    for row in frames:
        if row["status"] not in ("presented", "unpainted") or not row["stroke"] or not row["ink_through_ns"]:
            continue
        valid = times.get(row["stroke"])
        if valid is None:
            if earliest is not None and row["ink_through_ns"] >= earliest:
                issues.append("Ink watermark refers to a stroke with no contact receipt")
        elif row["ink_through_ns"] not in valid:
            issues.append("Ink watermark does not identify a logged real Down or Move sample in its stroke")
        elif row["status"] == "unpainted" and row["ink_from_ns"] not in valid:
            issues.append("Unpainted span start does not identify a logged real Down or Move sample in its stroke")
    return sorted(set(issues))


def movement_windows(samples):
    segments, holds = [], []
    start = index = 0
    while index + 1 < len(samples):
        stop = index
        point = (samples[index]["x"], samples[index]["y"])
        while stop + 1 < len(samples) and (samples[stop + 1]["x"], samples[stop + 1]["y"]) == point:
            stop += 1
        if samples[stop]["time_ns"] - samples[index]["time_ns"] >= 100 * NS_MS:
            if start < index:
                segments.append((start, index))
            holds.append((samples[index]["time_ns"], samples[stop]["time_ns"]))
            start = stop
        index = stop + 1
    if start < len(samples) - 1:
        segments.append((start, len(samples) - 1))
    planned = [(samples[begin]["time_ns"], samples[end]["time_ns"]) for begin, end in segments]
    sent = [(samples[begin]["sent_ns"], samples[end]["sent_ns"]) for begin, end in segments]
    return planned, sent, holds


def span_seconds(windows):
    return sum(end - begin for begin, end in windows) / 1e9


def submit_to_done_ms(frame):
    submit, done = frame["submit_ns"], frame["gpu_done_ns"]
    return (done - submit) / NS_MS if submit and done and done >= submit else None


def late_cause(previous, frame, history, events, budget, refresh, source, timestamps):
    gpu = frame["gpu_ms"] if timestamps and frame["gpu_ms"] is not None and frame["gpu_ms"] >= 0 else None
    render_cpu = frame.get("render_cpu_ms")
    owner_elapsed = frame.get("owner_ms")
    elapsed = submit_to_done_ms(frame)
    if gpu is not None and gpu > budget:
        return "GPU"
    if render_cpu is not None and render_cpu > budget:
        return "CPU"
    cpu_upper_bound_within_budget = (render_cpu is not None and owner_elapsed is not None
                                     and render_cpu >= 0 and owner_elapsed >= 0
                                     and render_cpu + owner_elapsed <= budget)
    if gpu is not None and cpu_upper_bound_within_budget and elapsed is not None and elapsed - gpu > budget:
        return "waiting"
    if source == "shown" and frame["gpu_done_ns"] and frame["shown_ns"] - frame["gpu_done_ns"] > 1e9 / refresh:
        return "pacing"
    baseline = statistics.median(history or [0])
    if frame["tile_misses"] is not None and frame["tile_misses"] > max(2 * baseline, baseline + 1):
        return "memory"
    if any(event["kind"] == "thermal" and previous["t_ns"] < event["t_ns"] <= frame["t_ns"] for event in events):
        return "heat"
    return "unknown"


def motion_metrics(rows, windows, planned, holds, events, budget, refresh, source, timestamps):
    fresh = [row for row in fresh_updates(rows) if not held_mark(row["ink_through_ns"], holds)]
    measured = []
    count = trailing_stalls = 0
    periods = set() if source == "gpu_done" and fresh else None
    phase = fresh[0]["t_ns"] if periods is not None else None
    gaps, late = [], []
    for index, ((begin, end), (planned_begin, planned_end)) in enumerate(zip(windows, planned)):
        interval = [row for row in fresh if begin <= row["t_ns"] <= end
                    and planned_begin <= row["ink_through_ns"] <= planned_end]
        if index == 0 and interval:
            begin = interval[0]["t_ns"]
        measured.append((begin, end))
        count += len(interval)
        if periods is not None:
            periods.update(math.floor((row["t_ns"] - phase) * refresh / 1e9) for row in interval)
        if end - (interval[-1]["t_ns"] if interval else begin) > 100 * NS_MS:
            trailing_stalls += 1
        history = [interval[0]["tile_misses"]] if interval and interval[0]["tile_misses"] is not None else []
        previous_rows = ([{"t_ns": begin}] + interval[:-1]) if index and interval else interval[:-1]
        frames = interval if index else interval[1:]
        for previous, frame in zip(previous_rows, frames):
            gap = (frame["t_ns"] - previous["t_ns"]) / NS_MS
            gaps.append(gap)
            if gap > 2 * budget:
                late.append({"present_id": frame["present_id"], "gap_ms": gap,
                             "cause": late_cause(previous, frame, history, events, budget, refresh, source, timestamps),
                             "gpu_ms": frame["gpu_ms"] if timestamps else None,
                             "submit_to_done_ms": submit_to_done_ms(frame), "render_cpu_ms": frame["render_cpu_ms"],
                             "owner_ms": frame["owner_ms"], "engine_ms": frame["engine_ms"],
                             "phases": frame["phases"], "tile_misses": frame["tile_misses"],
                             "submit_ns": frame["submit_ns"], "handoff_ns": frame["handoff_ns"],
                             "gpu_done_ns": frame["gpu_done_ns"], "shown_ns": frame["shown_ns"]})
            if frame["tile_misses"] is not None:
                history = (history + [frame["tile_misses"]])[-10:]
    return len(periods) if periods is not None else count, count, span_seconds(measured), gaps, trailing_stalls, late


def held_mark(mark, holds):
    return any(begin < mark <= end for begin, end in holds)


def limit_to_stroke(rows, samples):
    down, up = samples[0]["sent_ns"], samples[-1]["sent_ns"]
    last = up
    observed = []
    for row in rows:
        if row["t_ns"] < down:
            continue
        if row["t_ns"] > last + QUIET_NS:
            break
        observed.append(row)
        last = max(last, row["t_ns"])
    return observed


def measure_contact(samples, rows, done_rows, finals, unpainted_spans, events, rate, refresh, source, timestamps, previous_up):
    down, up = samples[0]["sent_ns"], samples[-1]["sent_ns"]
    planned_windows, windows, holds = movement_windows(samples)
    rows = limit_to_stroke(rows, samples)
    done_rows = limit_to_stroke(done_rows, samples)
    fresh = fresh_updates(rows)
    count, completions, duration, gaps, trailing, late = motion_metrics(rows, windows, planned_windows, holds, events, 1000 / rate, refresh, source, timestamps)
    updates = [row for row in done_rows if row["canvas_update"]]
    done_start = updates[0]["t_ns"] if updates else None
    done_windows = [(max(begin, done_start), end) if done_start is not None else (begin, end)
                    for begin, end in windows if done_start is None or done_start < end]
    completed = sum(begin <= row["t_ns"] <= end for begin, end in done_windows for row in updates)
    marks = [row["ink_through_ns"] for row in fresh]
    lag, age, missing = [], [], []
    for sample in samples:
        if sample["phase"] == "up" or held_mark(sample["time_ns"], holds):
            continue
        if any(begin <= sample["time_ns"] <= end for begin, end in unpainted_spans):
            continue
        index = bisect_left(marks, sample["time_ns"])
        if index == len(fresh) or fresh[index]["t_ns"] < sample["sent_ns"]:
            missing.append(sample["index"])
        else:
            lag.append((fresh[index]["t_ns"] - sample["sent_ns"]) / NS_MS)
            age.append((fresh[index]["t_ns"] - sample["time_ns"]) / NS_MS)
    first_ink = (fresh[0]["t_ns"] - down) / NS_MS if fresh else None
    final = next((row for row in finals if row["t_ns"] >= up), None)
    next_contact = previous_up is not None and 0 <= samples[0]["time_ns"] - previous_up <= 150 * NS_MS
    return {
        "contact": samples[0]["contact"], "gesture": samples[0]["gesture"], "down_ns": down, "up_ns": up,
        "planned_down_ns": samples[0]["time_ns"], "planned_up_ns": samples[-1]["time_ns"],
        "planned_hold_s": span_seconds(holds),
        "planned_moving_s": span_seconds(planned_windows), "moving_s": duration, "fresh_updates": count,
        "fresh_completions": completions if source == "gpu_done" else None,
        "completed_updates": completed, "completed_moving_s": span_seconds(done_windows), "gaps_ms": gaps,
        "trailing_stalls": trailing, "lag_ms": lag, "age_ms": age, "first_ink_ms": first_ink,
        "finish_ms": (final["t_ns"] - up) / NS_MS if final else None,
        "next_contact": next_contact, "next_ink_ms": first_ink if next_contact else None,
        "missing_indices": missing, "late": late,
    }


def summarize(contacts, score_rate, limits):
    gaps = [gap for contact in contacts for gap in contact["gaps_ms"]]
    lag = [value for contact in contacts for value in contact["lag_ms"]]
    ages = [value for contact in contacts for value in contact["age_ms"]]
    duration = sum(contact["moving_s"] for contact in contacts)
    completed_duration = sum(contact["completed_moving_s"] for contact in contacts)
    planned = sum(contact["planned_moving_s"] for contact in contacts)
    fresh = sum(contact["fresh_updates"] for contact in contacts)
    completions = [contact.get("fresh_completions") for contact in contacts]
    completion_rate = None
    if contacts and all(count is not None for count in completions):
        completion_rate = sum(completions) / duration if duration else 0 if planned else None
    completed = sum(contact["completed_updates"] for contact in contacts)
    metric = {
        "fresh_per_s": fresh / duration if duration else 0 if planned else None,
        "gap_p99_ms": quantile(gaps, .99),
        "first_ink_ms": max((c["first_ink_ms"] for c in contacts if c["first_ink_ms"] is not None), default=None),
        "stalls": sum(gap > 100 for gap in gaps) + sum(c["trailing_stalls"] for c in contacts),
        "lag_p95_ms": quantile(lag, .95),
        "finish_ms": max((c["finish_ms"] for c in contacts if c["finish_ms"] is not None), default=None),
        "next_ink_ms": max((c["next_ink_ms"] for c in contacts if c["next_ink_ms"] is not None), default=None),
    }
    verdicts, margins, misses, issues = {}, {}, [], []
    for name, value in metric.items():
        if value is None or (not score_rate and name not in ("first_ink_ms", "finish_ms", "next_ink_ms")):
            continue
        limit = limits[name]
        higher = name == "fresh_per_s"
        if higher and duration:
            required = duration * limit - len(contacts)
            verdicts[name] = fresh >= required
            margins[name] = (fresh - required) / (duration * limit)
            continue
        verdicts[name] = meets(value, limit, higher)
        if limit or value:
            margins[name] = ((value - limit if higher else limit - value) / limit) if limit else -value
    for contact in contacts:
        identity = contact["contact"]
        for name in ("first_ink_ms", "finish_ms", "next_ink_ms"):
            if contact[name] is None and (name != "next_ink_ms" or contact["next_contact"]):
                verdicts[name] = False
                publication = "final_stroke" if name == "finish_ms" else name
                misses.append(f"Contact {identity}: missing {publication} publication")
        if contact["missing_indices"]:
            if score_rate:
                verdicts["lag_p95_ms"] = False
            misses.append(f"Contact {identity}: {len(contact['missing_indices'])} moving samples have no covering publication")
    if not contacts:
        issues.append("No measured contacts")
    if score_rate and planned < MIN_MOVING_NS / 1e9:
        issues.append(f"Only {planned:.3f} s of planned movement (minimum 2 s)")
    stages = Counter(late["cause"] for contact in contacts for late in contact["late"])
    margin = min(margins.values(), default=None)
    if misses and (margin is None or margin >= 0):
        margin = None
    return {
        "contacts": len(contacts), "planned_moving_s": planned, "moving_s": duration, "fresh_updates": fresh,
        "completions_per_s": completion_rate,
        "completed_updates": completed, "completed_canvas_per_s": completed / completed_duration if completed_duration else None,
        "completed_canvas_rate_met": (completed >= completed_duration * limits["fresh_per_s"] - len(contacts)
                                      if score_rate and completed_duration else None),
        "completed_basis": "successful GPU-done canvas_update publications, including genuine refinements",
        "scheduled_age_p95_ms": quantile(ages, .95), "metrics": metric, "verdicts": verdicts,
        "margins": margins, "margin": margin, "misses": misses, "issues": issues,
        "status": "invalid" if issues else "miss" if False in verdicts.values() else "pass", "stages": dict(stages),
    }


def reduce_repeat(frames, samples, events, run, source, limits, refresh, timestamps, previous_up):
    rows, issues = observation_rows(frames, source)
    done_rows, done_issues = observation_rows(frames, "gpu_done")
    issues.extend(done_issues)
    contacts, sample_issues = contact_samples(samples)
    issues.extend(sample_issues)
    timing, sender_issues = sender_timing(samples)
    issues.extend(sender_issues)
    mapping, admissions, account_issues = accounting(contacts, events)
    issues.extend(account_issues)
    issues.extend(validate_watermarks(contacts, frames, mapping))
    sent = {sample["time_ns"]: sample["sent_ns"] for rows in contacts for sample in rows}
    if any(row["ink_through_ns"] in sent and row["t_ns"] < sent[row["ink_through_ns"]] for row in chain(rows, done_rows)):
        issues.append("Ink watermark observed before its sample was sent")
    issues.extend(f"{event['kind']}: {event.get('detail')}" for event in events if event["kind"] in INVALID_EVENTS)
    presented = group((row for row in rows if row["canvas_update"]), "stroke")
    completed = group((row for row in done_rows if row["canvas_update"]), "stroke")
    finals = [row for row in rows if row["final_stroke"] is not None]
    tails = defaultdict(list)
    for row in frames:
        if row["status"] == "unpainted" and row["ink_through_ns"]:
            tails[row["stroke"]].append((row["ink_from_ns"], row["ink_through_ns"]))
    measured, cold = [], []
    for contact in contacts:
        identity = contact[0]["contact"]
        stroke = mapping.get(identity)
        stroke_id = int(stroke) if stroke is not None else None
        final_rows = [row for row in finals if stroke_id is not None and row["final_stroke"] >= stroke_id]
        if any(row["final_stroke"] == stroke_id and row["t_ns"] < contact[-1]["sent_ns"] for row in final_rows):
            issues.append(f"Contact {identity}: final_stroke publication precedes lift")
        result = measure_contact(contact, presented[(stroke,)], completed[(stroke,)], final_rows, tails[stroke],
                                 events, limits["fresh_per_s"], refresh, source, timestamps, previous_up)
        admission = admissions.get(identity, {})
        result.update(admission=admission.get("admission", "unknown"), refusal=admission.get("refusal"),
                      memory_refusals=admission.get("memory_refusals"))
        if contact[0]["gesture"] in PRIME:
            cold.append(result)
        else:
            measured.append(result)
            previous_up = contact[-1]["time_ns"]
    if measured:
        summary = summarize(measured, run["rate_row"], limits)
        expected_contacts = {"hatching": 10, "flicks": 6, "block-in": 1, "long-sweep": 1, "rework": 1}.get(run["gesture"])
        if expected_contacts is not None and len(measured) != expected_contacts:
            issues.append(f"Expected {expected_contacts} measured contacts, observed {len(measured)}")
        if run["gesture"] == "hatching":
            spans = [(contact["planned_up_ns"] - contact["planned_down_ns"]) / NS_MS for contact in measured]
            lifts = [(b["planned_down_ns"] - a["planned_up_ns"]) / NS_MS for a, b in zip(measured, measured[1:])]
            if any(not 295 <= span <= 505 for span in spans) or any(not 95 <= lift <= 155 for lift in lifts):
                issues.append("Hatching differs from the planned 300–500 ms strokes and 100–150 ms lifts")
        elif run["gesture"] == "flicks":
            if any(abs((contact["planned_up_ns"] - contact["planned_down_ns"]) / NS_MS - 250) > 5 for contact in measured):
                issues.append("Flick duration differs from the planned 250 ms")
        elif run["gesture"] == "rework":
            if any(abs(contact["planned_hold_s"] - 1) > .05 for contact in measured):
                issues.append("Rework lacks the planned one-second stationary hold")
    else:
        summary = summarize([], run["rate_row"], limits)
    summary.update(sender_timing=timing, contact_rows=measured, integrity_issues=sorted(set(issues)))
    summary["issues"].extend(summary["integrity_issues"])
    if issues:
        summary["status"] = "invalid"
    return summary, measured, cold, previous_up


def reduce_run(run, record, frames, samples, events, issues, limits, refresh, timestamps, sustained):
    source, coverage = observation_source(frames)
    by_frame, by_sample, by_event = group(frames, "repeat"), group(samples, "repeat"), group(
        [event for event in events if event.get("repeat") is not None], "repeat")
    measured_ids = sorted({row["repeat"] for row in samples if row["gesture"] not in PRIME})
    expected = list(range(run["repeats"]))
    run_issues = list(issues)
    run_issues.extend(f"{event['kind']}: {event.get('detail')}" for event in events if event["kind"] in INVALID_EVENTS)
    if not any(event["kind"] == "run_end" for event in events):
        run_issues.append("No run_end event")
    if measured_ids != expected:
        run_issues.append(f"Expected repeats {expected}, observed {measured_ids}")
    repeats, steady, cold, previous_up = [], [], [], None
    ids = sorted(set(expected) | {row["repeat"] for row in samples})
    global_events = [event for event in events if event.get("repeat") is None]
    by_repeat_contacts = []
    for repeat in ids:
        result, measured, prime, previous_up = reduce_repeat(
            by_frame[(repeat,)], by_sample[(repeat,)], by_event[(repeat,)] + global_events,
            run, source, limits, refresh, timestamps, previous_up)
        cold.extend(prime)
        run_issues.extend(f"Repeat {repeat}: {problem}" for problem in result["integrity_issues"])
        if repeat in expected:
            result["repeat"] = repeat
            repeats.append(result)
            steady.extend(measured)
            by_repeat_contacts.append(measured)
            run_issues.extend(f"Repeat {repeat}: {problem}" for problem in result["issues"] if problem not in result["integrity_issues"])
    run_issues.extend(producer_pacing(record, repeats))
    heat, heat_issues = producer_thermal(record, repeats, events)
    run_issues.extend(heat_issues)
    summary = summarize(steady, run["rate_row"], limits)
    rates = [row["metrics"]["fresh_per_s"] for row in repeats if row["metrics"]["fresh_per_s"] is not None]
    spread, spread_failed = None, False
    if run["rate_row"] and len(rates) > 1:
        middle = statistics.median(rates)
        spread = (max(rates) - min(rates)) / middle if middle else 0 if max(rates) == 0 else None
        spread_failed = spread is None or spread >= MAX_SPREAD
    if any(row["status"] == "miss" for row in repeats):
        summary["status"] = "miss"
    margins = [row["margin"] for row in repeats if row["margin"] is not None]
    if margins:
        summary["margin"] = min(margins)
    if any(row["status"] == "miss" and row["margin"] is None for row in repeats) and (summary["margin"] or 0) >= 0:
        summary["margin"] = None
    summary.update(run, planned_repeats=run["repeats"], repeats=repeats, observation_source=source,
                   first_ink_basis="visible feedback", preview_biased=True,
                   preview_biased_metrics=list(PREVIEW_BIASED_METRICS), real_sample_latency_certified=False,
                   coverage=coverage, repeat_spread=spread,
                   thermal_repeats=heat, thermal_events=[event for event in events if event["kind"] == "thermal"],
                   rebuild_events=[event for event in events if event["kind"] == "rebuild" and
                                   (event["run"] == run["run"] or (record is not None and
                                    isinstance(event.get("detail"), dict) and event["detail"].get("before_run") == record["index"]))],
                   cold=summarize(cold, False, limits) if cold else None)
    if cold:
        summary["cold"]["contact_rows"] = cold
    if sustained:
        minutes = []
        for i in range(0, len(by_repeat_contacts), 10):
            minute = summarize([contact for rows in by_repeat_contacts[i:i + 10] for contact in rows], True, limits)
            minute["minute"] = i // 10 + 1
            minute_repeats = repeats[i:i + 10]
            if len(minute_repeats) < 10 or any(row["status"] == "invalid" for row in minute_repeats):
                minute["status"] = "invalid"
                minute["issues"].append("Minute includes incomplete or invalid repeats")
            elif any(row["status"] == "miss" for row in minute_repeats):
                minute["status"] = "miss"
            repeat_margins = [row["margin"] for row in minute_repeats if row["margin"] is not None]
            if repeat_margins:
                minute["margin"] = min(repeat_margins)
            minute_ids = {row["repeat"] for row in minute_repeats}
            minute["thermal_repeats"] = [repeat["thermal_start"] for repeat in minute_repeats]
            minute["thermal_events"] = [event for event in events if event["kind"] == "thermal" and event.get("repeat") in minute_ids]
            minutes.append(minute)
        summary["minutes"] = minutes
        if any(minute["status"] == "miss" for minute in minutes):
            summary["status"] = "miss"
        margins = [minute["margin"] for minute in minutes if minute["margin"] is not None]
        if margins:
            summary["margin"] = min(margins)
    summary["issues"].extend(run_issues)
    if summary["issues"]:
        summary["status"] = "invalid"
    elif spread_failed and not sustained:
        summary["status"] = "rerun"
        measured_spread = f"{spread:.1%}" if spread is not None else "undefined (zero median with nonzero repeats)"
        summary["issues"].append(f"Fresh-rate repeat spread {measured_spread} does not meet the 5% gate")
    return summary


def run_record_issues(run, record, index, plan):
    if record is None:
        return ["Missing meta.json run record"]
    issues = []
    for field, expected in (("index", index), ("run", run["run"]), ("brush_id", run["brush_id"]),
                            ("gesture", run["gesture"]), ("repeats", run["repeats"]),
                            ("size_px", run.get("size_px"))):
        if record.get(field) != expected:
            issues.append(f"Run metadata {field} differs from plan")
    resolved = record.get("resolved_size_px")
    if not isinstance(resolved, (int, float)) or not math.isfinite(resolved) or resolved <= 0:
        issues.append("Resolved brush size is missing")
    elif run.get("size_px") is not None and abs(resolved - run["size_px"]) > .5:
        issues.append(f"Resolved brush size {resolved:g} differs from requested {run['size_px']:g}")
    zoom = record.get("zoom")
    if not isinstance(zoom, (int, float)) or not math.isfinite(zoom) or zoom <= 0:
        issues.append("Resolved zoom is missing")
    elif isinstance(run["zoom"], (int, float)) and abs(zoom - run["zoom"]) > .005:
        issues.append("Resolved zoom differs from plan")
    profile = run["profile"] if run.get("profile") is not None else plan["profile"]
    detail = (run["detail"] if run.get("detail") is not None else plan["detail"]) or profile
    if record.get("detail") != detail or record.get("profile") != profile:
        issues.append("Producer recording flags differ from plan")
    if record.get("valid") is not True or record.get("failure") is not None:
        failure = record.get("failure") or {}
        issues.append(f"Producer run failed: {failure.get('kind', 'unknown')}: {failure.get('detail')}")
    if record.get("repeats_done") != run["repeats"]:
        issues.append(f"Producer finished {record.get('repeats_done')} of {run['repeats']} repeats")
    return issues


def run_environment(record, device, events, default_refresh, planned_refresh):
    if record is None:
        return None, default_refresh, []
    issues = []
    start = thermal(record.get("thermal_start"))
    if start == "unknown" and device.get("platform") not in ("windows", "web", "linux"):
        issues.append("Run thermal start is unknown on a platform with a thermal API")
    elif start not in ("unknown", "0", "1", "none", "nominal", "light", "fair"):
        issues.append(f"Run thermal start above light: {start}")
    starts = [measured_refresh(event["detail"].get("refresh_hz")) for event in events
              if event["kind"] == "repeat_begin" and isinstance(event.get("detail"), dict)]
    refresh = starts[0] if starts else None
    end = measured_refresh(record.get("refresh_hz_end"))
    if refresh is None:
        issues.append("Measured run starting refresh rate is missing")
    if end is None:
        issues.append("Measured run ending refresh rate is missing")
    measured = [hz for hz in (*starts, end) if hz is not None]
    if measured and max(measured) - min(measured) > .5:
        issues.append(f"Run refresh mode changed: {min(measured):g} to {max(measured):g} Hz")
    if planned_refresh is not None and any(abs(hz - planned_refresh) > .5 for hz in measured):
        issues.append(f"Measured refresh does not match plan {planned_refresh:g} Hz (±0.5 Hz)")
    for event in events:
        if event["kind"] in ("refresh", "refresh_change"):
            detail = event.get("detail")
            before = measured_refresh(detail.get("from")) if isinstance(detail, dict) else None
            after = measured_refresh(detail.get("to")) if isinstance(detail, dict) else None
            if event["kind"] == "refresh_change" or (before is not None and after is not None and abs(after - before) > .5):
                issues.append(f"Run refresh mode changed: {detail}")
    return refresh, refresh or default_refresh, issues


def producer_thermal(record, repeats, events):
    raw = (record or {}).get("thermal_repeats")
    readings = [thermal(value) for value in raw] if isinstance(raw, list) else []
    issues = []
    valid = (record or {}).get("valid") is True
    if record is not None and not isinstance(raw, list):
        issues.append("Missing producer per-repeat thermal records")
    if valid and len(readings) != len(repeats):
        issues.append("Producer thermal records do not cover every repeat")
    if readings and readings[0] != thermal(record.get("thermal_start")):
        issues.append("Producer first-repeat thermal differs from run start")
    begin_events = group((event for event in events if event["kind"] == "repeat_begin"), "repeat")
    for repeat in repeats:
        index = repeat["repeat"]
        has_reading = 0 <= index < len(readings)
        repeat["thermal_start"] = readings[index] if has_reading else "unknown"
        begin = begin_events[(index,)]
        if valid and (not has_reading or len(begin) != 1 or not isinstance(begin[0].get("detail"), dict)
                      or "thermal" not in begin[0]["detail"] or thermal(begin[0]["detail"]["thermal"]) != repeat["thermal_start"]):
            issues.append(f"Repeat {index}: Producer thermal differs from repeat_begin receipt")
            repeat["issues"].append("Producer thermal differs from repeat_begin receipt")
            repeat["status"] = "invalid"
            repeat["margin"] = None
    return readings, issues


def producer_pacing(record, repeats):
    if record is None:
        return []
    pacing = record.get("pacing")
    if not isinstance(pacing, list) or any(not isinstance(entry, dict) for entry in pacing):
        return ["Missing producer per-repeat pacing records"]
    issues = []
    if record.get("valid") is True and [entry.get("repeat") for entry in pacing] != list(range(len(repeats))):
        issues.append("Producer pacing records do not cover each repeat once in order")
    for repeat in repeats:
        entries = [entry for entry in pacing if entry.get("repeat") == repeat["repeat"]]
        timing = repeat["sender_timing"]
        problems = []
        if len(entries) != 1:
            if record.get("valid") is True:
                problems.append("Missing or duplicate producer pacing record")
        else:
            entry = entries[0]
            repeat["producer_pacing"] = entry
            if any(entry.get(field) != timing[key] for field, key in (("sends", "batches"), ("late", "late"), ("early", "early"))):
                problems.append("Producer pacing differs from sample timestamps")
            if entry.get("verdict") is not None:
                problems.append(f"Producer pacing failed: {entry['verdict']}")
        if problems:
            repeat["issues"].extend(problems)
            repeat["status"] = "invalid"
            repeat["margin"] = None
            issues.extend(f"Repeat {repeat['repeat']}: {problem}" for problem in problems)
    return issues


def ladder_placement(record, samples, events):
    if record is None:
        return None
    placement = record.get("placement")
    placed = [event.get("detail") for event in events if event["kind"] == "placement"]
    if not isinstance(placement, dict) or not placed or any(not isinstance(event, dict)
            or event.get("path_document") is None for event in placed):
        return None
    visible = placement.get("visible")
    zoom = record.get("zoom")
    diameter = record.get("resolved_size_px")
    if not visible or len(visible) != 4 or not isinstance(zoom, (int, float)) or not isinstance(diameter, (int, float)):
        return None
    real = [row for row in samples if row["gesture"] not in PRIME and row["x"] is not None and row["y"] is not None]
    if not real:
        return None
    x, y, w, h = visible
    margin = min(min(row["x"] - x, x + w - row["x"], row["y"] - y, y + h - row["y"]) for row in real)
    return {"path": placement["path"], "path_document": placed[-1]["path_document"], "zoom": zoom,
            "footprint_clipped": diameter * zoom / 2 > margin + 1e-6}


def reduce(directory):
    meta, frames, samples, events, done = read_results(directory)
    plan, device = validate_plan(meta["plan"], directory), meta["device"]
    refresh, refresh_end = refresh_of(meta)
    planned_refresh = measured_refresh(plan.get("refresh_hz"))
    default_refresh = refresh or planned_refresh or TIER_RATES[plan["tier"]]
    limits = sweep_targets(plan["tier"], default_refresh)
    issues = meta_issues(meta, done, frames, samples, events)
    identity = None
    if plan["platform"] == "apple":
        receipt = Path(directory).parent / "apple-device.json"
        if receipt.is_file():
            identity = json.loads(receipt.read_text())
        if (not isinstance(identity, dict) or identity.get("device") != plan["target_device"]
                or identity.get("model") not in APPLE_PRODUCTS[plan["target_device"]] or not identity.get("serial")):
            issues.append("Apple device identity missing or differs from plan")
    frame_runs, sample_runs, event_runs = group(frames, "run"), group(samples, "run"), group(events, "run")
    global_events = event_runs[(None,)]
    known = {str(run["run"]) for run in plan["runs"]}
    unexpected = {key for key, in set(frame_runs) | set(sample_runs) | set(event_runs) if key is not None} - known
    if unexpected:
        issues.append(f"Unexpected run identifiers: {', '.join(sorted(unexpected))}")
    records = {record["index"]: record for record in meta.get("runs", [])}
    if len(records) != len(meta.get("runs", [])) or set(records) - set(range(len(plan["runs"]))):
        issues.append("Invalid or duplicate run indices in meta.json")
    runs = []
    for index, run in enumerate(plan["runs"]):
        key = (str(run["run"]),)
        record = records.get(index)
        run_events = event_runs[key] + global_events
        refresh_start, run_refresh, environment_issues = run_environment(
            record, device, event_runs[key], default_refresh, planned_refresh)
        run_issues = issues + run_record_issues(run, record, index, plan) + environment_issues
        placement = ladder_placement(record, sample_runs[key], event_runs[key]) if plan["kind"] == "ladder" else None
        if plan["kind"] == "ladder" and placement is None:
            run_issues.append("Missing measured ladder placement")
        target = [event["detail"] for event in event_runs[key] if event["kind"] == "target_layer"]
        target_layer = target[-1] if target else None
        if record and record.get("valid") is True and plan["document"]["kind"] == "working":
            if (not isinstance(target_layer, dict) or target_layer.get("layer") is None
                    or target_layer.get("layer") != record.get("layer") or target_layer.get("tool") != record.get("tool")):
                run_issues.append("Working drawing target layer missing or differs from run record")
        reduced = reduce_run(run, record, frame_runs[key], sample_runs[key], run_events,
                             run_issues, sweep_targets(plan["tier"], run_refresh), run_refresh,
                             bool(device.get("timestamp_queries")), plan["kind"] == "sustained")
        if placement is not None:
            reduced["ladder_placement"] = placement
        reduced["thermal_start"] = thermal((record or {}).get("thermal_start"))
        reduced["thermal_end"] = thermal((record or {}).get("thermal_end"))
        reduced["refresh_hz_start"] = refresh_start
        reduced["refresh_hz_end"] = measured_refresh((record or {}).get("refresh_hz_end"))
        reduced["sweep_targets"] = sweep_targets(plan["tier"], run_refresh)
        reduced["run_record"] = record
        reduced["resolved_size_px"] = record.get("resolved_size_px") if record else None
        reduced["failure_kind"] = ((record or {}).get("failure") or {}).get("kind")
        reduced["target_layer"] = target_layer
        runs.append(reduced)
    return {"directory": str(directory), "meta": meta, "done": done, "sweep_targets": limits, "device_identity": identity,
            "thermal_start": thermal(meta.get("thermal_start")), "thermal_end": thermal(meta.get("thermal_end")),
            "refresh_hz_start": refresh, "refresh_hz_end": refresh_end, "issues": issues, "runs": runs}


def result_dirs(paths):
    return sorted({item.parent for path in map(Path, paths) for name in ("meta.json", "done.json")
                   for item in path.rglob(name)})

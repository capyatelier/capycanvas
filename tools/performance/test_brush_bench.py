import csv
import json
import math
import plistlib
import subprocess
import tarfile
from pathlib import Path
from types import SimpleNamespace
from zipfile import ZipFile

import pytest

import brush_bench as cli
import brush_bench_launch as launch
from bench_analyze import quantile
from brush_bench_plan import DEEP_NAMES, LADDER_SIZES, brushes, make_plan, read_plan, select_named, write_plan
from brush_bench_results import (
    FRAME_FLOAT, FRAME_INT, FRAME_TEXT, INVALID_EVENTS, SAMPLE_FLOAT, SAMPLE_INT, SAMPLE_TEXT,
    STALL_MS, late_cause, reduce, ladder_placement, summarize, sweep_targets, motion_metrics,
)

MS = 1_000_000
SECOND = 1_000 * MS


class Case:
    def __init__(self, directory, *, gesture="block-in", repeats=3, duration_ms=2000, kind="screen", shown=True):
        self.directory = directory
        self.plan = make_plan("tcl", kind, brushes())
        self.plan["runs"] = [dict(self.plan["runs"][0], run="pencil", brush_id=2, brush_name="Pencil", gesture=gesture,
                                  repeats=repeats, duration_ms=duration_ms, rate_row=gesture not in ("hatching", "flicks"))]
        self.plan["run_id"] = "sample-run"
        self.meta = {
            "schema": "capy-brush-bench/2", "clock": "monotonic_ns",
            "build": {"commit": "0123456789abcdef", "profile": "release", "features": ["bench"], "app_id": launch.BENCH_APP_ID},
            "device": {"platform": "android", "adapter": {"name": "Mali G52", "vendor": 5045, "device": 1,
                                                          "driver": "Mali", "backend": "Vulkan"}, "refresh_hz_start": 60,
                       "refresh_hz_end": 60, "timestamp_queries": True, "shown_source": "presented" if shown else "gpu_done"},
            "plan": self.plan, "thermal_start": 0, "thermal_end": 1,
            "runs": [{"run": "pencil", "index": 0, "brush_id": 2, "gesture": gesture, "size_px": None,
                      "resolved_size_px": 22, "zoom": .4, "repeats": repeats, "repeats_done": repeats, "valid": True,
                      "thermal_start": 0, "thermal_end": 1, "refresh_hz_end": 60, "failure": None, "detail": False, "profile": False}],
        }
        self.frames, self.samples, self.events = [], [], []
        self.shown = shown
        self.contact_id = 0
        self.valid = True
        self.repeat_refresh = {}
        self.repeat_thermal = {}

    def event(self, kind, repeat=None, time=SECOND, detail=None):
        self.events.append(dict(run=0, repeat=repeat, t_ns=time, kind=kind, detail=detail))

    def frame(self, repeat, stroke, mark, time, **fields):
        row = dict(run=0, repeat=repeat, frame=len(self.frames), present_id=len(self.frames) + 1,
                   status="presented", stroke=stroke, ink_through_ns=mark, submit_ns=time - 5 * MS,
                   handoff_ns=time - 3 * MS, canvas_update=int(bool(stroke and mark)), final_stroke="", ink_from_ns=None,
                   gpu_done_ns=time - 2 * MS, shown_ns=time if self.shown else 0,
                   shown_status="confirmed" if self.shown else "none", owner_ms=3, engine_ms=2,
                   render_cpu_ms=2, gpu_ms=3, phases="deposit=2", dabs=1,
                   paint_pages=1, preview_pages=0, composited_px=1000, passes=2, tile_misses=0, resident_pages=5)
        row.update(fields)
        self.frames.append(row)
        return row

    def stroke(self, repeat, down, *, duration=2080, step=16, delay=10, gesture=None, finish=40,
               fresh_every=1, prime=False, tail_delay=None, hold=None):
        contact = str(self.contact_id)
        stroke = str(1000 + self.contact_id)
        self.contact_id += 1
        rows = []
        move_times = [round(i * step * MS) for i in range(math.ceil(duration / step)) if i * step < duration]
        for i, time in enumerate([*move_times, duration * MS]):
            phase = "down" if i == 0 else "up" if i == len(move_times) else "move"
            point = time
            if hold and hold[0] * MS <= time <= hold[1] * MS:
                point = hold[0] * MS
            row = dict(run=0, repeat=repeat, gesture="prime" if prime else gesture or self.plan["runs"][0]["gesture"],
                       contact=contact, index=i, phase=phase, time_ns=down + time, deadline_ns=down + time,
                       sent_ns=down + time, x=point / SECOND, y=.4, pressure=.6, altitude_deg=55, azimuth_deg=0)
            self.samples.append(row)
            rows.append(row)
        for i, row in enumerate(rows[:-1]):
            time = row["time_ns"]
            if hold and hold[0] * MS < time - down < hold[1] * MS:
                continue
            if i % fresh_every and i != len(rows) - 2:
                continue
            shown_time = time + delay * MS
            if tail_delay is not None and i == len(rows) - 2:
                shown_time = rows[-1]["sent_ns"] + tail_delay * MS
            self.frame(repeat, stroke, time, shown_time)
        last_mark = rows[-2]["time_ns"]
        self.frame(repeat, stroke, last_mark, rows[-1]["sent_ns"] + max(finish, tail_delay or 0) * MS, final_stroke=stroke)
        self.event("contact_end", repeat, rows[-1]["sent_ns"], {"contact": contact, "stroke": stroke,
                                                               "input_events_delta": len(rows), "committed_strokes_delta": 1, "refusal": None,
                                                               "admission": "admitted", "memory_refusals": 0, "samples": len(rows)})
        return rows, stroke

    def write(self):
        self.directory.mkdir(parents=True, exist_ok=True)
        records, begin_events = [], []
        for record in self.meta["runs"]:
            record = dict(record)
            pacing, heat = [], []
            for repeat in range(record["repeats"]):
                samples = [row for row in self.samples if row["run"] == record["index"] and row["repeat"] == repeat]
                if not samples:
                    continue
                batches = {row["deadline_ns"]: row["sent_ns"] for row in samples}
                delays = [sent - deadline for deadline, sent in batches.items()]
                pacing.append({"repeat": repeat, "sends": len(batches), "late": sum(delay > 2 * MS for delay in delays),
                               "early": sum(delay < 0 for delay in delays), "worst_late_ms": max(0, *delays) / MS, "verdict": None})
                state = self.repeat_thermal.get(repeat, record["thermal_start"])
                heat.append(state)
                begin_events.append(dict(run=record["index"], repeat=repeat, kind="repeat_begin", t_ns=samples[0]["time_ns"] - MS,
                                         detail={"refresh_hz": self.repeat_refresh.get(repeat, 60), "thermal": state}))
            record.setdefault("pacing", pacing)
            record.setdefault("thermal_repeats", heat)
            records.append(record)
        (self.directory / "meta.json").write_text(json.dumps(dict(self.meta, runs=records)))
        frame_fields = ("run", "repeat", "present_id", "frame", "status", "stroke", "ink_through_ns", "submit_ns",
                        "handoff_ns", "gpu_done_ns", "shown_ns", "shown_status", "owner_ms", "engine_ms",
                        "render_cpu_ms", "gpu_ms", "phases", "dabs", "paint_pages", "preview_pages",
                        "composited_px", "passes", "tile_misses", "resident_pages", "canvas_update", "final_stroke", "ink_from_ns")
        sample_fields = ("run", "repeat", "gesture", "contact", "index", "phase", "time_ns", "deadline_ns", "sent_ns",
                         "x", "y", "pressure", "altitude_deg", "azimuth_deg")
        assert set(frame_fields) == set((*FRAME_TEXT, *FRAME_INT, *FRAME_FLOAT))
        assert set(sample_fields) == set((*SAMPLE_TEXT, *SAMPLE_INT, *SAMPLE_FLOAT))
        for file, rows, fields in (("frames.csv", self.frames, frame_fields), ("samples.csv", self.samples, sample_fields)):
            with (self.directory / file).open("w", newline="") as stream:
                writer = csv.DictWriter(stream, fieldnames=fields)
                writer.writeheader()
                writer.writerows(rows)
        events = begin_events + self.events + [dict(run=0, repeat=None, kind="run_end", t_ns=1000 * SECOND, detail=None)]
        (self.directory / "events.jsonl").write_text("".join(json.dumps(event) + "\n" for event in events))
        done = {"run_id": self.plan["run_id"], "build": self.meta["build"], "plan_sha256": "0" * 64,
                "runs": len(records), "frames": len(self.frames), "samples": len(self.samples), "valid": self.valid}
        (self.directory / "done.json").write_text(json.dumps(done))
        return self.directory

    def result(self):
        return reduce(self.write())["runs"][0]


def published(times):
    return [dict(t_ns=time, ink_through_ns=time, canvas_update=1, tile_misses=0, present_id=i, gpu_ms=None,
                 owner_ms=0, engine_ms=0, render_cpu_ms=0, phases="", submit_ns=time, handoff_ns=time,
                 gpu_done_ns=time, shown_ns=time) for i, time in enumerate(times, 1)]


def scored_contact(contact, moving_s, updates, **fields):
    return dict(dict(contact=contact, moving_s=moving_s, completed_moving_s=moving_s, planned_moving_s=6,
                     fresh_updates=updates, completed_updates=updates, gaps_ms=[], tails_ms=[], lag_ms=[20],
                     age_ms=[20], first_ink_ms=20, finish_ms=30, next_contact=False, next_ink_ms=None,
                     missing_indices=[], late=[]), **fields)


def normal(tmp_path, **kwargs):
    case = Case(tmp_path, **kwargs)
    for repeat in range(case.plan["runs"][0]["repeats"]):
        case.stroke(repeat, (10 + repeat * 10) * SECOND)
    return case


def test_plans_use_all_current_visible_presets():
    catalog = brushes()
    assert len(catalog) == 123
    assert len({brush["brush_id"] for brush in catalog}) == 123
    assert "Loaded Oil" not in {brush["brush_name"] for brush in catalog}
    assert len(select_named(catalog, DEEP_NAMES)) == 32
    screen = make_plan("movinkpad14", "screen", catalog)
    assert len(screen["runs"]) == 246
    assert screen["document"] == {"kind": "photo", "w": 9504, "h": 6336, "path": "capy-tier-61mp.jpg"}
    for name, large in (("Pencil", 600), ("Oil Paint", 512), ("Smudge", 512), ("Liquify Push", 512)):
        rows = [run for run in screen["runs"] if run["brush_name"] == name]
        assert [row["size_px"] for row in rows] == [None, large]
        assert all(row["gesture"] == "block-in" and row["repeats"] == 3 for row in rows)
    deep = make_plan("movinkpad14", "deep", catalog, [brush["brush_id"] for brush in catalog[-10:]])
    assert deep["document"]["kind"] == "working"
    assert len([row for row in deep["runs"] if row["zoom"] == 1.0]) == len(deep["runs"]) // 4
    assert {row["gesture"] for row in deep["runs"]} == {"hatching", "block-in", "long-sweep", "flicks", "rework", "side-shading"}
    ladder = make_plan("ipad_m4", "ladder", catalog)
    assert set(row["size_px"] for row in ladder["runs"]) == set(LADDER_SIZES)
    assert all(row["fit_size_px"] == 8192 for row in ladder["runs"])
    with pytest.raises(ValueError):
        make_plan("tcl", "ladder", catalog)
    with pytest.raises(ValueError):
        make_plan("iphone11", "deep", catalog)
    sustained = make_plan("tcl", "sustained", catalog)
    assert {row["brush_name"] for row in sustained["runs"]} == {"Pencil", "Oil Paint", "Airbrush"}
    assert all(row["repeats"] == 100 and row["duration_ms"] == 6000 for row in sustained["runs"])
    for plan in (screen, deep, ladder, sustained):
        assert plan["detail"] is False and plan["profile"] is False
        assert all(row["detail"] is False and row["profile"] is False for row in plan["runs"])


def test_watermark_metrics_and_cold_separation(tmp_path):
    case = normal(tmp_path)
    case.stroke(-1, SECOND, duration=32, step=16, prime=True)
    row = case.frames[20]
    case.frame(row["repeat"], row["stroke"], row["ink_through_ns"], row["shown_ns"] + 3 * MS)
    case.frame(row["repeat"], row["stroke"], row["ink_through_ns"] + SECOND, row["shown_ns"] + 4 * MS,
               status="discarded", shown_status="none", shown_ns=0)
    case.frame(0, "", 0, 10 * SECOND + 1 * MS)
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["observation_source"] == "shown"
    assert result["coverage"]["discarded"] == 1
    assert result["cold"]["contacts"] == 1
    assert result["contacts"] == 3
    assert result["fresh_updates"] == 390
    assert result["completed_updates"] > result["fresh_updates"]
    assert result["metrics"]["fresh_per_s"] == pytest.approx(130 / 2.070)
    assert result["metrics"]["gap_p99_ms"] == 16
    assert result["metrics"]["first_ink_ms"] == 10
    assert result["metrics"]["lag_p95_ms"] == 10
    assert result["metrics"]["finish_ms"] == 40
    assert result["metrics"]["stalls"] == 0
    assert result["metrics"]["next_ink_ms"] is None
    assert result["repeat_spread"] == pytest.approx(0)


def test_repeated_v1_header_is_rejected(tmp_path):
    out = tmp_path / "results"
    case = Case(out, repeats=1)
    case.stroke(0, SECOND, duration=32, step=16)
    case.meta["schema"] = "capy-brush-bench/1"
    case.write()
    frames = out / "frames.csv"
    with frames.open(newline="") as stream:
        reader = csv.DictReader(stream)
        aliases = {"owner_ms": "cpu_owner_ms", "engine_ms": "cpu_engine_ms", "render_cpu_ms": "cpu_render_ms"}
        header = [aliases.get(field, field) for field in reader.fieldnames if field not in ("handoff_ns", "canvas_update", "final_stroke", "ink_from_ns")]
        header.insert(header.index("gpu_ms"), "cpu_total_ms")
        rows = [dict({aliases.get(key, key): value for key, value in row.items()}, cpu_total_ms="5") for row in reader]
    with frames.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=header, extrasaction="ignore")
        writer.writeheader()
        writer.writerow(rows[0])
        writer.writeheader()
        writer.writerows(rows[1:])
    staged = launch.effective_plan(case.plan, None, out)
    done = json.loads((out / "done.json").read_text())
    done.update(frames=len(rows) + 2, plan_sha256=launch.bench_builds.sha256(staged))
    (out / "done.json").write_text(json.dumps(done))
    with pytest.raises(ValueError, match="frames.csv row count differs from completion receipt"):
        launch.verify_results(out, case.plan, case.meta["build"])
    with pytest.raises(ValueError, match="Repeated header in frames.csv: 3"):
        reduce(out)
    report = tmp_path / "report.html"
    cli.report(SimpleNamespace(directories=[out], out=report))
    assert "Repeated header in frames.csv: 3" in report.read_text()


def test_v2_two_repeat_receipt_reduction_and_report(tmp_path):
    out = tmp_path / "results"
    case = normal(out, repeats=2)
    case.meta["runs"][0]["size_px"] = case.plan["runs"][0]["size_px"] = 300
    case.meta["runs"][0]["resolved_size_px"] = 300
    case.frames[0]["handoff_ns"] = case.frames[0]["gpu_done_ns"] + MS
    case.write()
    staged = launch.effective_plan(case.plan, None, out)
    done = json.loads((out / "done.json").read_text())
    done["plan_sha256"] = launch.bench_builds.sha256(staged)
    (out / "done.json").write_text(json.dumps(done))
    lines = (out / "frames.csv").read_text().splitlines()
    assert lines.count(lines[0]) == 1 and len(lines) - 1 == done["frames"]
    launch.verify_results(out, case.plan, case.meta["build"])
    report = reduce(out)
    assert not report["issues"]
    assert report["runs"][0]["status"] == "pass"
    assert report["runs"][0]["resolved_size_px"] == 300
    assert len(report["runs"][0]["repeats"]) == 2
    assert "Brush bench results" in cli.report_html([report])


def test_cursor_and_final_settlement_do_not_add_completed_updates(tmp_path):
    case = normal(tmp_path, repeats=1)
    before = case.result()
    start = case.frames[10]
    case.frame(0, start["stroke"], start["ink_through_ns"], start["shown_ns"] + MS, canvas_update=0,
               frame=start["frame"], owner_ms=None, engine_ms=None, render_cpu_ms=None, gpu_ms=None)
    final = case.frames[-2]
    assert final["final_stroke"] == final["stroke"]
    final.update(canvas_update=0, stroke="0", ink_through_ns=0)
    case.frame(0, final["stroke"], final["ink_through_ns"], final["shown_ns"] + 100 * MS, canvas_update=0)
    after = case.result()
    assert after["fresh_updates"] == before["fresh_updates"]
    assert after["completed_updates"] == before["completed_updates"]
    assert after["metrics"]["finish_ms"] == before["metrics"]["finish_ms"]


@pytest.mark.parametrize("shown", [True, False])
def test_terminal_publication_after_next_down_and_missing_flick_tail(tmp_path, shown):
    case = Case(tmp_path, repeats=1, gesture="flicks", duration_ms=2250, shown=shown)
    for i in range(6):
        case.stroke(0, 10 * SECOND + i * 375 * MS, duration=250, step=10, finish=200 if i == 0 else 40)
    first_final = next(row for row in case.frames if row["final_stroke"] == "1000")
    first_final.update(final_stroke="", canvas_update=0)
    clock = "shown_ns" if shown else "gpu_done_ns"
    later = next(row for row in case.frames if row["stroke"] == "1001" and row[clock] >= first_final[clock])
    later["final_stroke"] = "1000"
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    first, second = result["repeats"][0]["contact_rows"][:2]
    assert first["finish_ms"] == (205 if shown else 203)
    assert second["finish_ms"] == (40 if shown else 38)
    assert second["first_ink_ms"] == (10 if shown else 8)
    later["final_stroke"] = ""
    result = case.result()
    assert result["status"] == "miss"
    assert not result["verdicts"]["finish_ms"]
    assert result["repeats"][0]["contact_rows"][0]["finish_ms"] == (415 if shown else 413)
    assert not any("missing final_stroke" in miss for miss in result["misses"])
    last = next(row for row in case.frames if row["final_stroke"] == "1005")
    last["final_stroke"] = ""
    result = case.result()
    assert "Contact 5: missing final_stroke publication" in result["misses"]
    for row in case.frames:
        if row["final_stroke"] and int(row["final_stroke"]) >= 1000:
            row["final_stroke"] = ""
    result = case.result()
    assert "Contact 0: missing final_stroke publication" in result["misses"]


def test_hold_restart_includes_leading_gap_and_excludes_held_marks(tmp_path):
    case = Case(tmp_path, repeats=1, gesture="rework", duration_ms=7000)
    case.stroke(0, 10 * SECOND, duration=7000, step=10, hold=(3000, 4000))
    # Preserve the delayed final stationary sample but remove paint updates for
    # 200 ms after the moving segment resumes.
    case.frames = [row for row in case.frames if not (14 * SECOND < row["ink_through_ns"] < 14200 * MS)]
    result = case.result()
    contact = result["repeats"][0]["contact_rows"][0]
    assert result["status"] == "miss"
    assert result["metrics"]["stalls"] >= 1
    assert max(contact["gaps_ms"]) >= 200


def test_pacing_late_limit_applies_to_each_repeat(tmp_path):
    case = normal(tmp_path, repeats=2)
    late = [row for row in case.samples if row["repeat"] == 0][5:7]
    for row in late:
        row["sent_ns"] += 3 * MS
    result = case.result()
    assert result["status"] == "invalid"
    assert result["repeats"][0]["sender_timing"]["late"] == 2
    assert result["repeats"][1]["sender_timing"]["late"] == 0
    assert any("Repeat 0: Sender late in 2/" in issue for issue in result["issues"])


def test_missing_stroke_receipt_invalidates_run(tmp_path):
    case = normal(tmp_path)
    for event in case.events:
        del event["detail"]["stroke"]
    result = case.result()
    assert result["status"] == "invalid"
    assert any("stroke" in issue for issue in result["issues"])


def test_predicted_or_unlogged_watermark_is_invalid(tmp_path):
    case = normal(tmp_path)
    case.frames[5]["ink_through_ns"] += 1
    result = case.result()
    assert result["status"] == "invalid"
    assert any("watermark" in issue for issue in result["issues"])


def test_no_shown_and_no_gpu_timestamps_is_labelled_completion(tmp_path):
    case = normal(tmp_path, shown=False)
    case.meta["device"]["timestamp_queries"] = False
    for row in case.frames:
        row["gpu_ms"] = None
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["observation_source"] == "gpu_done"
    assert result["metrics"]["first_ink_ms"] == 8
    assert result["metrics"]["lag_p95_ms"] == 8
    assert result["metrics"]["finish_ms"] == 38
    assert result["coverage"]["confirmed_fraction"] == 0


def test_inferred_and_missing_shown_are_never_mixed_into_series(tmp_path):
    case = normal(tmp_path)
    for row in case.frames[:20]:
        row["shown_status"] = "inferred"
    result = case.result()
    assert result["observation_source"] == "gpu_done"
    assert result["metrics"]["first_ink_ms"] == 8
    assert result["coverage"]["inferred"] == 20
    for row in case.frames:
        row["shown_status"] = "confirmed"
    case.frames[1].update(shown_status="none", shown_ns=0)
    result = case.result()
    assert result["observation_source"] == "shown"
    assert result["coverage"]["confirmed_fraction"] >= .99
    assert result["fresh_updates"] == 389
    assert result["metrics"]["lag_p95_ms"] == 10


def test_next_stroke_and_lag_use_same_contact_after_lift(tmp_path):
    case = Case(tmp_path, gesture="hatching", repeats=1, duration_ms=5300)
    for i in range(10):
        case.stroke(0, (10 * SECOND) + i * 500 * MS, duration=400, step=16, tail_delay=160 if i == 0 else None)
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["metrics"]["finish_ms"] == 160
    assert result["metrics"]["next_ink_ms"] == 10
    first = result["repeats"][0]["contact_rows"][0]
    assert not first["missing_indices"]
    assert max(first["lag_ms"]) == 176
    assert "fresh_per_s" not in result["verdicts"]
    assert "gap_p99_ms" not in result["verdicts"]


@pytest.mark.parametrize("shown", [True, False])
def test_ink_that_lands_more_than_two_seconds_after_lift_counts_against_first_ink_and_lag(tmp_path, shown):
    def last_hatch_lands_after(finish):
        case = Case(tmp_path / str(finish), gesture="hatching", repeats=1, duration_ms=5300, shown=shown)
        for i in range(10):
            case.stroke(0, 10 * SECOND + i * 500 * MS, duration=400, step=16, finish=finish if i == 9 else 40)
        case.frames = [row for row in case.frames if row["stroke"] != "1009" or row["final_stroke"] == "1009"]
        return case.result()

    gpu = 0 if shown else 2
    for finish in (1900, 2100):
        result = last_hatch_lands_after(finish)
        last = result["repeats"][0]["contact_rows"][9]
        assert result["status"] == "miss"
        assert last["first_ink_ms"] == 400 + finish - gpu
        assert result["metrics"]["first_ink_ms"] == 400 + finish - gpu
        assert result["metrics"]["next_ink_ms"] == 400 + finish - gpu
        assert not last["missing_indices"]
        assert len(last["lag_ms"]) == 25
        assert min(last["lag_ms"]) >= finish
        assert not result["verdicts"]["first_ink_ms"]


def test_flicks_are_latency_only_not_invalid_for_few_updates(tmp_path):
    case = Case(tmp_path, gesture="flicks", repeats=1, duration_ms=2100)
    for i in range(6):
        case.stroke(0, (10 * SECOND) + i * 350 * MS, duration=250, step=16)
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["contacts"] == 6
    assert "fresh_per_s" not in result["verdicts"]
    assert result["metrics"]["first_ink_ms"] == 10
    assert result["metrics"]["next_ink_ms"] == 10


def test_slow_long_contact_is_a_miss_not_invalid(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.stroke(0, 10 * SECOND, fresh_every=12)
    result = case.result()
    assert result["status"] == "miss", result["issues"]
    assert result["fresh_updates"] < 50
    assert result["metrics"]["fresh_per_s"] < 10
    assert result["metrics"]["gap_p99_ms"] > 100
    assert result["metrics"]["stalls"] > 0
    assert result["metrics"]["lag_p95_ms"] > 50


def test_trailing_stall_counts_even_without_another_fresh_update(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.stroke(0, 10 * SECOND)
    final = case.frames[-2]
    for frame in case.frames[-18:-2]:
        frame["ink_through_ns"] = case.frames[-19]["ink_through_ns"]
    final.update(shown_ns=12 * SECOND + 120 * MS, gpu_done_ns=12 * SECOND + 118 * MS,
                 submit_ns=12 * SECOND + 115 * MS, handoff_ns=12 * SECOND + 117 * MS)
    result = case.result()
    assert result["status"] == "miss"
    assert result["metrics"]["stalls"] >= 1
    assert max(result["repeats"][0]["contact_rows"][0]["tails_ms"]) > 100


def test_rework_hold_does_not_join_gaps(tmp_path):
    case = Case(tmp_path, repeats=1, gesture="rework", duration_ms=7000)
    case.stroke(0, 10 * SECOND, duration=7000, step=10, hold=(3000, 4000))
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["planned_moving_s"] == 6
    assert result["metrics"]["stalls"] == 0
    assert result["metrics"]["gap_p99_ms"] == pytest.approx(10)
    assert result["metrics"]["fresh_per_s"] >= 60


@pytest.mark.parametrize("changes,history,events,source,timestamps,expected", [
    ({"gpu_ms": 20}, [0], [], "shown", True, "GPU"),
    ({"render_cpu_ms": 20}, [0], [], "shown", True, "CPU"),
    ({"gpu_done_ns": 100 * MS, "submit_ns": 55 * MS}, [0], [], "gpu_done", True, "waiting"),
    ({"shown_ns": 120 * MS, "gpu_done_ns": 90 * MS}, [0], [], "shown", True, "pacing"),
    ({"tile_misses": 12}, [1, 2, 1], [], "gpu_done", False, "memory"),
    ({}, [0], [{"kind": "thermal", "t_ns": 90 * MS}], "gpu_done", False, "heat"),
    ({"gpu_ms": 100}, [0], [], "gpu_done", False, "unknown"),
    ({"owner_ms": 100, "engine_ms": 95, "render_cpu_ms": 2}, [0], [], "gpu_done", True, "unknown"),
    ({"owner_ms": 14, "engine_ms": 12, "render_cpu_ms": 1, "gpu_done_ns": 100 * MS, "submit_ns": 55 * MS}, [0], [], "gpu_done", True, "waiting"),
    ({"gpu_ms": None, "gpu_done_ns": 100 * MS, "submit_ns": 55 * MS}, [0], [], "gpu_done", False, "unknown"),
])
def test_late_stage_causes(changes, history, events, source, timestamps, expected):
    previous = {"t_ns": 50 * MS}
    frame = dict(t_ns=120 * MS, owner_ms=3, engine_ms=2, render_cpu_ms=2, gpu_ms=3, submit_ns=110 * MS,
                 gpu_done_ns=116 * MS, shown_ns=120 * MS, tile_misses=0)
    frame.update(changes)
    assert late_cause(previous, frame, history, events, 1000 / 60, 60, source, timestamps) == expected


def test_stage_split_in_reduction(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.stroke(0, 10 * SECOND, fresh_every=4)
    for row in case.frames:
        row["gpu_ms"] = 20
    result = case.result()
    assert result["status"] == "miss"
    assert result["stages"]["GPU"] > 0
    assert "GPU" in cli.report_html([reduce(case.directory)])


@pytest.mark.parametrize("missing_updates,expected", [(0, True), (2, True), (3, False)])
def test_t8_gpen_rate_allows_one_frame_per_contact_edge(missing_updates, expected):
    durations = (5.974811001, 5.978826155, 5.981765155)
    counts = (358, 359, 359)
    contacts = [scored_contact(str(i), duration, count - (missing_updates if i == 0 else 0), gaps_ms=[16.7],
                               first_ink_ms=25.198231, finish_ms=249.801307)
                for i, (duration, count) in enumerate(zip(durations, counts))]
    limits = sweep_targets("low", 59.99999880000002)
    result = summarize(contacts, True, limits)
    assert result["fresh_updates"] == 1076 - missing_updates
    assert result["moving_s"] == pytest.approx(17.935402311)
    assert result["metrics"]["fresh_per_s"] == pytest.approx((1076 - missing_updates) / 17.935402311)
    assert result["metrics"]["fresh_per_s"] < limits["fresh_per_s"]
    assert result["completed_canvas_per_s"] == result["metrics"]["fresh_per_s"]
    assert result["verdicts"]["fresh_per_s"] is expected
    assert result["completed_canvas_rate_met"] is expected
    assert (result["margins"]["fresh_per_s"] >= 0) is expected


def test_tcl_gpu_done_bins_the_captured_completion_windows_at_refresh():
    fixture = json.loads((Path(__file__).parent / "fixtures/brush-bench-tcl-refresh.json").read_text())
    refresh = fixture["refresh_hz"]
    contacts = []
    for index, (record, expected) in enumerate(zip(fixture["contacts"], (356, 355, 355))):
        start = (index + 1) * 20 * SECOND + 123456789
        end = start + record["duration_ns"]
        rows = published(start + offset for offset in record["completion_offsets_ns"])
        windows = [(start, end)]
        binned, raw, duration, gaps, tails, _ = motion_metrics(
            rows, windows, windows, [], [], 1000 / refresh, refresh, "gpu_done", False)
        shown, shown_raw, shown_duration, shown_gaps, _, _ = motion_metrics(
            rows, windows, windows, [], [], 1000 / refresh, refresh, "shown", False)
        assert binned == expected
        assert abs(binned - record["scanouts"]) <= 3
        assert raw == shown == shown_raw == len(record["completion_offsets_ns"])
        assert duration == shown_duration == record["duration_ns"] / 1e9
        assert gaps == shown_gaps
        contacts.append(scored_contact(str(index), duration, binned, fresh_completions=raw, completed_updates=raw,
                                       gaps_ms=gaps, tails_ms=tails))
    result = summarize(contacts, True, sweep_targets("low", refresh))
    assert result["fresh_updates"] == 1066
    assert result["metrics"]["fresh_per_s"] == pytest.approx(1066 / result["moving_s"])
    assert result["completions_per_s"] == pytest.approx(2153 / result["moving_s"])
    assert result["metrics"]["fresh_per_s"] < 60 < result["completions_per_s"]
    assert result["verdicts"]["fresh_per_s"] is False


@pytest.mark.parametrize("periods,step_ns", [(2, 22_222_400), (3, 33_333_250)])
def test_display_paced_budgets_and_stalls_allow_one_clock_microsecond(periods, step_ns):
    refresh = 90.00023
    start = 10 * SECOND
    rows = published(start + i * step_ns for i in range(200))
    windows = [(start, rows[-1]["t_ns"] + STALL_MS * MS + 1)]
    count, _, moving, gaps, tails, late = motion_metrics(rows, windows, windows, [], [], 1000 / refresh, refresh, "shown", False)
    contact = scored_contact("0", moving, count, gaps_ms=gaps + [STALL_MS + .0000005], tails_ms=tails,
                             lag_ms=[33.3337], first_ink_ms=22.2224, late=late)
    result = summarize([contact], True, sweep_targets("top", refresh))
    assert result["metrics"]["gap_p99_ms"] == pytest.approx(step_ns / MS)
    assert result["verdicts"]["gap_p99_ms"] is (periods == 2)
    assert bool(result["stages"]) is (periods == 3)
    assert result["verdicts"]["lag_p95_ms"] and result["verdicts"]["first_ink_ms"]
    assert (result["metrics"]["stalls"], result["boundary_stalls"], result["verdicts"]["stalls"]) == (0, 2, True)


def test_gpu_done_report_shows_binned_and_raw_rates(tmp_path):
    case = Case(tmp_path, shown=False)
    for repeat in range(3):
        case.stroke(repeat, (10 + repeat * 10) * SECOND, step=8)
    case.write()
    report = reduce(tmp_path)
    row = report["runs"][0]
    assert row["observation_source"] == "gpu_done"
    assert row["metrics"]["fresh_per_s"] < row["completions_per_s"]
    html = cli.report_html([report])
    assert "Refresh-binned fresh/s" in html
    assert "Raw completions/s" in html


def test_repeat_spread_marks_rerun(tmp_path):
    case = Case(tmp_path)
    for repeat, step in enumerate((16, 16, 20)):
        case.stroke(repeat, (10 + repeat * 10) * SECOND, step=step)
    result = case.result()
    assert result["status"] == "rerun"
    assert result["repeat_spread"] >= .05
    assert "spread" in result["issues"][-1]


@pytest.mark.parametrize("kind", sorted(INVALID_EVENTS))
def test_invalid_events_named(tmp_path, kind):
    case = normal(tmp_path)
    case.event(kind, 1, detail={"test": True})
    case.valid = False
    result = case.result()
    assert result["status"] == "invalid"
    assert any(kind in issue for issue in result["issues"])


@pytest.mark.parametrize("failure", ["early", "late", "accounting", "missing-end", "short"])
def test_input_and_planned_movement_gates(tmp_path, failure):
    case = normal(tmp_path) if failure != "short" else Case(tmp_path, repeats=1)
    if failure == "early":
        case.samples[2]["sent_ns"] -= MS
    elif failure == "late":
        for row in case.samples[1:12]:
            row["sent_ns"] += 3 * MS
    elif failure == "accounting":
        case.events[0]["detail"]["input_events_delta"] -= 1
    elif failure == "missing-end":
        case.events.pop()
    else:
        case.stroke(0, 10 * SECOND, duration=1000)
    result = case.result()
    assert result["status"] == "invalid", result


def test_refresh_cap_thermal_and_hardware_gates(tmp_path):
    case = normal(tmp_path)
    case.plan.update(tier="top", device="chrome_movinkpad14", target_device="movinkpad14", platform="web")
    case.meta["thermal_start"] = None
    case.meta["runs"][0]["thermal_start"] = None
    case.meta["device"]["platform"] = "web"
    case.meta["build"].update(app_id=launch.WEB_APP_ID, profile="dev-perf")
    report = reduce(case.write())
    assert report["thermal_start"] == "unknown"
    assert report["sweep_targets"]["fresh_per_s"] == 60
    assert report["runs"][0]["status"] == "pass"
    case.meta["runs"][0]["thermal_start"] = 3
    case.meta["runs"][0]["refresh_hz_end"] = 120
    case.meta["build"]["profile"] = "dev"
    case.meta["device"]["adapter"]["name"] = "llvmpipe"
    result = case.result()
    assert result["status"] == "invalid"
    assert any("thermal" in issue.lower() for issue in result["issues"])
    assert any("refresh" in issue.lower() for issue in result["issues"])
    assert any("release profile" in issue for issue in result["issues"])
    assert any("Hardware GPU" in issue for issue in result["issues"])


def test_run_environment_is_independent_of_plan_endpoints(tmp_path):
    case = normal(tmp_path)
    case.meta["thermal_start"] = 3
    case.meta["device"]["refresh_hz_end"] = 90
    assert case.result()["status"] == "pass"
    case.event("refresh", repeat=0, detail={"from": 60, "to": 90})
    result = case.result()
    assert result["status"] == "invalid"
    assert any("Run refresh mode changed" in issue for issue in result["issues"])


def test_ladder_clipping_uses_actual_radius_along_measured_path():
    record = {"zoom": 1.0, "resolved_size_px": 64,
              "placement": {"visible": [0, 0, 200, 200], "path": [50, 80, 100, 40], "footprint_clipped": True}}
    samples = [{"gesture":"long-sweep", "x": 50, "y":100}, {"gesture":"long-sweep", "x":150,"y":100}]
    events = [{"kind":"placement","detail":{"path_document":[[50,80],[150,120]]}}]
    result = ladder_placement(record, samples, events)
    assert result["footprint_clipped"] is False
    record["resolved_size_px"] = 128
    assert ladder_placement(record, samples, events)["footprint_clipped"] is True


def test_generated_plan_requires_host_fields(tmp_path):
    plan = make_plan("tcl", "screen", brushes()[:1])
    path = tmp_path / "plan.json"
    del plan["runs"][0]["rate_row"]
    write_plan(path, plan)
    with pytest.raises(ValueError, match="missing rate_row"):
        read_plan(path)


def test_apple_resolver_rejects_wrong_model_and_ambiguity(monkeypatch):
    plan = make_plan("ipad_m4", "screen", brushes()[:1])
    devices = [SimpleNamespace(model="iPad16,6", serial="M4"), SimpleNamespace(model="iPad13,16", serial="M1")]
    monkeypatch.setattr(launch,"load_devices",lambda:SimpleNamespace(attached=lambda *args,**kw: devices))
    assert launch.resolve_apple_device(plan,None) == "M4"
    assert launch.resolve_apple_device(plan,"M4") == "M4"
    with pytest.raises(ValueError,match="matching the plan"):
        launch.resolve_apple_device(plan,"M1")
    devices.append(SimpleNamespace(model="iPad16,5",serial="SECOND"))
    with pytest.raises(ValueError,match="matching the plan"):
        launch.resolve_apple_device(plan,None)
    assert launch.resolve_apple_device(plan,"SECOND") == "SECOND"


def test_apple_reducer_checks_actual_reserved_model(tmp_path):
    case = normal(tmp_path / "results")
    case.plan.update(device="ipad_m4", target_device="ipad_m4", platform="apple", tier="top")
    case.meta["device"]["platform"] = "apple"
    case.write()
    receipt = tmp_path / "apple-device.json"
    receipt.write_text(json.dumps({"device":"ipad_m4","model":"iPad13,16","serial":"TEST"}))
    assert "Apple device identity missing or differs from plan" in reduce(case.directory)["issues"]
    receipt.write_text(json.dumps({"device":"ipad_m4","model":"iPad16,6","serial":"TEST"}))
    result = reduce(case.directory)
    assert result["device_identity"]["model"] == "iPad16,6"
    assert not result["issues"]
    assert "iPad16,6" in cli.report_html([result])


def test_apple_launch_checks_reserved_model_before_install(tmp_path, monkeypatch):
    plan = make_plan("ipad_m4", "screen", brushes()[:1])
    monkeypatch.setenv("CAPY_APPLE_DEVICE_ID","M1")
    monkeypatch.setenv("CAPY_APPLE_DEVICE_MODEL","iPad13,16")
    monkeypatch.setattr(launch,"command",lambda *args,**kw:pytest.fail("wrong model must not be installed"))
    with pytest.raises(ValueError,match="Reserved Apple model"):
        launch.apple(tmp_path/"plan.json",plan,{},tmp_path/"results",60)


def test_missing_gpu_done_and_incorrect_receipt_counts_invalid(tmp_path):
    case = normal(tmp_path)
    case.frames[3]["gpu_done_ns"] = 0
    directory = case.write()
    done = json.loads((directory / "done.json").read_text())
    done["frames"] += 1
    (directory / "done.json").write_text(json.dumps(done))
    result = reduce(directory)["runs"][0]
    assert result["status"] == "invalid"
    assert any("GPU-done" in issue for issue in result["issues"])
    assert any("counts" in issue for issue in result["issues"])


def test_sustained_reports_ten_minutes(tmp_path):
    case = Case(tmp_path, kind="sustained", repeats=100, duration_ms=6000)
    for repeat in range(100):
        case.stroke(repeat, (10 + repeat * 8) * SECOND, duration=6000, step=1000 if repeat < 90 else 2000)
    case.repeat_thermal.update({repeat: "moderate" for repeat in range(90, 100)})
    result = case.result()
    minutes = result["minutes"]
    assert len(minutes) == 10
    assert [row["minute"] for row in minutes] == list(range(1, 11))
    assert all(row["planned_moving_s"] == 60 for row in minutes)
    assert minutes[0]["thermal_repeats"] == ["0"] * 10
    assert minutes[-1]["thermal_repeats"] == ["moderate"] * 10
    assert minutes[-1]["metrics"]["fresh_per_s"] < minutes[0]["metrics"]["fresh_per_s"]
    assert result["status"] == "miss"
    assert "Minute" in cli.report_html([reduce(case.directory)])


def test_ladder_stops_each_brush_after_first_nonpass(tmp_path, monkeypatch):
    catalog = brushes()[:2]
    plan = make_plan("movinkpad14", "ladder", catalog)
    calls = []

    def rung(plan, *_):
        sizes = {row["size_px"] for row in plan["runs"]}
        assert len(sizes) == 1
        size = sizes.pop()
        calls.append((size, [row["brush_id"] for row in plan["runs"]]))
        return {"runs": [dict(row, status="miss" if size >= (128 if row["brush_id"] == catalog[0]["brush_id"] else 256)
                                             else "pass", margin=-.1, issues=[]) for row in plan["runs"]]}

    monkeypatch.setattr(cli, "run_one", rung)
    result = cli.run_ladder(plan, tmp_path, tmp_path / "ladder", "test", None)
    assert [size for size, _ in calls] == [64, 128, 256]
    assert len(calls[-1][1]) == 1
    assert result[str(catalog[0]["brush_id"])]["last_pass_px"] == 64
    assert result[str(catalog[1]["brush_id"])]["last_pass_px"] == 128
    html_path = tmp_path / "ladder.html"
    cli.report(SimpleNamespace(directories=[tmp_path / "ladder"], out=html_path))
    assert "Largest passing size" in html_path.read_text()


def test_ladder_stops_when_only_document_path_changes(tmp_path, monkeypatch):
    plan = make_plan("movinkpad14", "ladder", brushes()[:1])
    identity = str(plan["runs"][0]["brush_id"])
    def rung(plan, *_):
        row = plan["runs"][0]
        start = 0 if row["size_px"] == 64 else 10
        return {"runs":[dict(row,status="pass",margin=0,issues=[],
                             ladder_placement={"path":[10,10,100,100],"path_document":[[start,0],[100+start,100]],
                                               "zoom":1.0,"footprint_clipped":False})]}
    monkeypatch.setattr(cli,"run_one",rung)
    result=cli.run_ladder(plan,tmp_path/"build",tmp_path/"ladder","owner",None)
    assert result[identity]["last_pass_px"] == 64
    assert result[identity]["stopped"]["status"] == "invalid"
    assert any("document trajectory" in issue for issue in result[identity]["stopped"]["issues"])


def test_abba_reserves_and_releases_named_device(tmp_path, monkeypatch):
    plan = make_plan("tcl", "screen", brushes()[:1])
    plan_path = write_plan(tmp_path / "plan.json", plan)
    calls = []
    monkeypatch.setattr(cli, "build_receipt", lambda *args: {"commit": "test"})
    monkeypatch.setattr(cli, "source_photo", lambda *args: None)
    monkeypatch.setattr(cli, "command", lambda argv: calls.append(tuple(argv)))
    monkeypatch.setattr(cli, "run_one", lambda plan, build, *args: calls.append(build.name))
    args = SimpleNamespace(plan=plan_path, device="tcl", device_id=None, build=[tmp_path / "A", tmp_path / "B"],
                           out=tmp_path / "runs", photo_dir=tmp_path, owner="test_owner")
    cli.run(args)
    assert calls[1:-1] == ["A", "B", "B", "A"]
    assert calls[0][-6:-4] == ("reserve", "tcl")
    assert calls[-1][-2:] == ("release", "tcl")


def test_receipt_verification_and_private_identity(tmp_path, monkeypatch):
    case = normal(tmp_path / "results")
    case.write()
    staged = launch.effective_plan(case.plan, None, case.directory)
    done_path = case.directory / "done.json"
    done = json.loads(done_path.read_text())
    done["plan_sha256"] = launch.bench_builds.sha256(staged)
    done_path.write_text(json.dumps(done))
    launch.verify_results(case.directory, case.plan, case.meta["build"])
    done["plan_sha256"] = "x"
    done_path.write_text(json.dumps(done))
    with pytest.raises(ValueError, match="plan hash"):
        launch.verify_results(case.directory, case.plan, case.meta["build"])
    monkeypatch.setenv("CAPY_APPLICATION_ID", "art.capycanvas")
    with pytest.raises(ValueError, match="dedicated bench"):
        launch.private_app({"app_id": "art.capycanvas"})
    assert launch.private_app({"app_id": launch.BENCH_APP_ID}) == launch.BENCH_APP_ID


def test_quantile_retains_nearest_rank():
    assert quantile([], .99) is None
    assert quantile([3, 1, 2], .5) == 2
    assert quantile([1, 2, 3], .99) == 3


def test_worst_screen_requires_qualified_size_rows():
    catalog = brushes()
    plan = make_plan("movinkpad14", "screen", catalog)
    rows = [dict(row, status="miss", margin=-row["brush_id"] / 1000) for row in plan["runs"]]
    report = {"meta": {"plan": plan}, "runs": rows}
    expected = sorted((brush["brush_id"] for brush in catalog), reverse=True)[:10]
    assert cli.worst_screen([report], "movinkpad14", catalog) == expected
    rows[0]["status"] = "rerun"
    with pytest.raises(ValueError, match="qualified screen measurements"):
        cli.worst_screen([report], "movinkpad14", catalog)


def test_run_record_proves_resolved_size_and_unknown_thermal(tmp_path):
    case = normal(tmp_path)
    case.meta["runs"][0]["thermal_start"] = None
    assert case.result()["status"] == "invalid"
    case.meta["runs"][0]["thermal_start"] = 0
    case.plan["runs"][0]["size_px"] = 300
    case.meta["runs"][0].update(size_px=300, resolved_size_px=299)
    result = case.result()
    assert result["status"] == "invalid"
    assert any("Resolved brush size" in issue for issue in result["issues"])
    case.meta["runs"][0]["resolved_size_px"] = 300
    result = case.result()
    assert result["status"] == "pass"
    assert result["resolved_size_px"] == 300
    case.meta["runs"][0]["size_px"] = 301
    assert "Run metadata size_px differs from plan" in case.result()["issues"]


@pytest.mark.parametrize("adapter", [None, {}, {"name": ""}, {"name": "SwiftShader"}, {"name": "Microsoft WARP"}])
def test_missing_or_software_adapter_is_invalid(tmp_path, adapter):
    case = normal(tmp_path)
    case.meta["device"]["adapter"] = adapter
    assert "Hardware GPU not established" in case.result()["issues"]


@pytest.mark.parametrize(("kind", "detail"), [
    ("forwarded_launch", "forwarded"),
    ("check_timeout", {"waiting_for": "the opened document"}),
])
def test_failed_launch_with_empty_streams_is_invalid(tmp_path, kind, detail):
    case = normal(tmp_path)
    case.meta["runs"] = []
    case.write()
    for file in ("frames.csv", "samples.csv"):
        (tmp_path / file).write_text("")
    (tmp_path / "events.jsonl").write_text(json.dumps({"run": None, "repeat": None, "kind": kind,
                                                       "t_ns": 1, "detail": detail}) + "\n")
    done = json.loads((tmp_path / "done.json").read_text())
    done.update(valid=False, frames=0, samples=0, runs=0)
    (tmp_path / "done.json").write_text(json.dumps(done))
    report = reduce(tmp_path)
    assert "Producer marked collection invalid without a failure event" not in report["issues"]
    result = report["runs"][0]
    assert result["status"] == "invalid"
    assert f"{kind}: {detail}" in result["issues"]


def test_one_missed_repeat_cannot_be_hidden_in_pooled_rate(tmp_path):
    case = Case(tmp_path)
    for repeat, step in enumerate((16.4, 16.4, 17.0)):
        case.stroke(repeat, (10 + repeat * 10) * SECOND, step=step)
    row = case.result()
    assert row["repeat_spread"] < .05
    assert row["metrics"]["fresh_per_s"] >= 60
    assert row["repeats"][-1]["status"] == "miss"
    assert row["status"] == "miss"


def test_build_step_records_artifact_digest(tmp_path):
    artifact = tmp_path / "site"
    artifact.mkdir()
    (artifact / "index.html").write_text("bench page")
    path = launch.create_build_receipt(tmp_path, "web", artifact, "0123456789abcdef", "dev-perf")
    data = json.loads(path.read_text())
    assert set(data) == {"commit", "profile", "artifact", "app_id", "activity", "sha256", "platform"}
    assert data["artifact"] == "site"
    assert data["activity"] is None
    assert data["app_id"] == "art.capycanvas.web"
    assert data["profile"] == "dev-perf"
    assert launch.build_receipt(tmp_path, "web")["sha256"] == data["sha256"]
    (artifact / "index.html").write_text("changed page")
    with pytest.raises(ValueError, match="hash mismatch"):
        launch.build_receipt(tmp_path, "web")


@pytest.mark.parametrize(("with_photo", "failure"), [
    (False, None), (True, None), (True, "input_hash"), (True, "receipt"), (True, "result_hash"), (True, "timeout"),
])
def test_android_launch_uses_run_as_and_verifies_before_cleanup(tmp_path, monkeypatch, with_photo, failure):
    calls = []
    monkeypatch.setenv("ANDROID_SERIAL", "reserved-test-serial")
    monkeypatch.setattr(launch, "load_devices", lambda: SimpleNamespace(adb=lambda: "adb"))
    plan = make_plan("tcl", "screen", brushes()[:1])
    photo = tmp_path / "source photo.jpg"
    photo.write_bytes(b"test photo")
    if with_photo:
        plan["document"].update(path=str(photo), sha256=launch.bench_builds.sha256(photo))
    else:
        plan["document"] = {"kind": "blank", "w": 4248, "h": 2832}
    plan["run_id"] = "mock-run"
    build = {"artifact": "bench.apk", "app_id": launch.BENCH_APP_ID, "activity": launch.BENCH_ACTIVITY}
    out = tmp_path / "results"
    app = ("adb", "shell", "run-as", launch.BENCH_APP_ID)
    staging = "/data/local/tmp/capy-bench/mock-run"
    remote_input = "files/bench/mock-run"
    remote_out = "files/bench/results/mock-run"
    poll_test = (*app, "test", "-f", f"{remote_out}/done.json")
    delete_staging = ("adb", "shell", "rm", "-rf", staging)
    delete_app_files = (*app, "rm", "-rf", remote_input, remote_out)

    def fake_command(argv, **kwargs):
        call = tuple(map(str, argv))
        calls.append(call)
        stdout, returncode = "", 0
        if call == ("adb", "shell", "dumpsys", "package", launch.BENCH_APP_ID):
            stdout = "pkgFlags=[ DEBUGGABLE HAS_CODE ]"
        elif call == ("adb", "shell", "pm", "clear", launch.BENCH_APP_ID):
            assert not (tmp_path / "effective-plan.json").exists()
            stdout = "Success"
        elif call == poll_test:
            returncode = int(calls.count(poll_test) == 1)
        elif call == ("adb", "shell", "pidof", launch.BENCH_APP_ID):
            stdout = "1234"
        elif call == (*app, "cat", f"{remote_out}/done.json"):
            stdout = "{}"
        elif call[:5] == (*app, "sha256sum"):
            paths = call[5:]
            lines = []
            for path in paths:
                if path.startswith(remote_out + "/"):
                    local = out / Path(path).name
                elif path.endswith("/plan.json"):
                    local = tmp_path / "effective-plan.json"
                else:
                    assert path == f"{remote_input}/fixture.jpg"
                    local = photo
                lines.append(f"{launch.bench_builds.sha256(local)}  {path}")
            if failure == "input_hash" and paths[0].startswith(remote_input + "/"):
                lines[0] = "0" * 64 + "  " + paths[0]
            if failure == "result_hash" and paths[0].startswith(remote_out + "/"):
                lines[0] = "0" * 64 + "  " + paths[0]
            stdout = "\n".join(lines)
        elif call[1:5] == ("shell", "am", "start", "-W"):
            stdout = "Status: ok"
        return SimpleNamespace(stdout=stdout, stderr="", returncode=returncode)

    def fake_poll(read_done, timeout):
        assert read_done() == ""
        if failure == "timeout":
            raise TimeoutError("Bench did not write done.json")
        assert read_done() == "{}"
        calls.append(("done",))

    def fake_pull(adb, app_id, name, destination):
        calls.append(("pulled", adb, app_id, name, destination))
        destination.mkdir()
        for filename in launch.FILES:
            (destination / filename).write_text(filename)

    def fake_verify(*args):
        calls.append(("verified",))
        if failure == "receipt":
            raise ValueError("receipt verification failed")

    monkeypatch.setattr(launch, "command", fake_command)
    monkeypatch.setattr(launch, "poll_done", fake_poll)
    monkeypatch.setattr(launch, "pull_android_results", fake_pull)
    monkeypatch.setattr(launch, "verify_results", fake_verify)
    if failure == "timeout":
        with pytest.raises(TimeoutError, match="Bench did not write done.json"):
            launch.android(tmp_path / "plan.json", plan, build, out, 60)
    elif failure:
        with pytest.raises(ValueError, match="hash mismatch" if failure.endswith("hash") else "receipt verification failed"):
            launch.android(tmp_path / "plan.json", plan, build, out, 60)
    else:
        launch.android(tmp_path / "plan.json", plan, build, out, 60)

    preflight = ("adb", "shell", "dumpsys", "package", launch.BENCH_APP_ID)
    clear = ("adb", "shell", "pm", "clear", launch.BENCH_APP_ID)
    assert calls.count(clear) == 1
    assert calls.index(preflight) < calls.index(clear) < next(i for i, call in enumerate(calls) if call[:4] == app)
    assert not any("/sdcard/" in str(arg) for call in calls for arg in call)
    assert not any(call[:2] == ("adb", "pull") for call in calls)
    assert (*app, "mkdir", remote_input) in calls
    effective = json.loads((tmp_path / "effective-plan.json").read_text())
    assert effective["document"].get("path") == ("fixture.jpg" if with_photo else None)
    pushes = [call for call in calls if call[:2] == ("adb", "push")]
    assert pushes[0][-1] == f"{staging}/plan.json"
    assert [call[-1] for call in pushes[1:]] == ([f"{staging}/fixture.jpg"] if with_photo else [])
    assert (*app, "cp", *(call[-1] for call in pushes), remote_input) in calls
    assert delete_staging in calls
    stops = [i for i, call in enumerate(calls) if call[1:4] == ("shell", "am", "force-stop")]
    assert len(stops) == 1 and stops[-1] == len(calls) - 1
    assert all(calls[i][-1] == launch.BENCH_APP_ID for i in stops)
    if failure == "input_hash":
        assert not any(call[1:5] == ("shell", "am", "start", "-W") for call in calls)
    else:
        start = next(call for call in calls if call[1:5] == ("shell", "am", "start", "-W"))
        assert start[-2:] == (launch.PLAN_EXTRA, "mock-run/plan.json")
        assert calls.index(delete_staging) < calls.index(start)
        collected = ("pulled", "adb", launch.BENCH_APP_ID, "mock-run", out)
        if failure == "timeout":
            assert calls.count(poll_test) == 1 and collected in calls
            assert ("verified",) not in calls
        else:
            assert calls.count(poll_test) == 2
            assert calls.index(("done",)) < calls.index(collected) < calls.index(("verified",))
    if failure:
        assert delete_app_files not in calls
    else:
        result_hash = (*app, "sha256sum", *(f"{remote_out}/{filename}" for filename in launch.FILES))
        assert calls.index(("verified",)) < calls.index(result_hash) < calls.index(delete_app_files) < stops[-1]


def test_android_rejects_results_directory_as_run_name(tmp_path, monkeypatch):
    monkeypatch.setenv("ANDROID_SERIAL", "reserved-test-serial")
    monkeypatch.setattr(launch, "load_devices", lambda: SimpleNamespace(adb=lambda: "adb"))
    plan = make_plan("tcl", "screen", brushes()[:1])
    plan["run_id"] = "results"
    build = {"artifact": "bench.apk", "app_id": launch.BENCH_APP_ID, "activity": launch.BENCH_ACTIVITY}
    monkeypatch.setattr(launch, "command", lambda *args, **kwargs: pytest.fail("Device command for reserved run name"))
    with pytest.raises(ValueError, match="reserved for the results directory"):
        launch.android(tmp_path / "plan.json", plan, build, tmp_path / "results", 60)


def test_android_pull_streams_tar_and_extracts_results(tmp_path, monkeypatch):
    archive = tmp_path / "mock.tar"
    source = tmp_path / "source"
    source.mkdir()
    for filename in launch.FILES:
        (source / filename).write_text(filename)
    with tarfile.open(archive, "w") as stream:
        stream.add(source, arcname="mock-run")
    real_run = subprocess.run
    calls = []

    def fake_run(argv, **kwargs):
        calls.append(tuple(argv))
        if argv[0] == "adb":
            kwargs["stdout"].write(archive.read_bytes())
            assert kwargs["check"]
            return SimpleNamespace(returncode=0)
        return real_run(argv, **kwargs)

    monkeypatch.setattr(launch.subprocess, "run", fake_run)
    out = tmp_path / "results"
    launch.pull_android_results("adb", launch.BENCH_APP_ID, "mock-run", out)
    assert calls[0] == ("adb", "exec-out", "run-as", launch.BENCH_APP_ID, "tar", "-c", "-C",
                        "files/bench/results", "mock-run")
    assert {path.name for path in out.iterdir()} == set(launch.FILES)
    assert all((out / filename).read_text() == filename for filename in launch.FILES)


def test_linux_commands_are_bench_locked_without_display_override(tmp_path, monkeypatch):
    monkeypatch.setenv("CAPY_GPU_ALLOW_DISPLAY", "1")
    monkeypatch.setattr(launch.sys, "platform", "linux")
    calls = []
    monkeypatch.setattr(launch, "desktop_process", lambda *args: calls.append(args))
    plan = make_plan("linux", "screen", brushes()[:1])
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 9504, "h": 6336})
    launch.linux(tmp_path / "plan.json", plan, {"artifact": "bench"}, tmp_path / "results", 60)
    argv, env, *_ = calls[0]
    assert argv[0] == launch.GPU_PICK
    assert argv[1:4] == ["run", "bench", "--"]
    assert "CAPY_GPU_ALLOW_DISPLAY" not in env


def test_report_includes_invalid_collection_reason(tmp_path):
    failure = {"error": "device lost <test>"}
    (tmp_path / "launch-failure.json").write_text(json.dumps(failure))
    out = tmp_path / "summary.html"
    cli.report(SimpleNamespace(directories=[tmp_path], out=out))
    assert "device lost &lt;test&gt;" in out.read_text()


@pytest.mark.parametrize("kind", ["too_hot", "refresh_mismatch", "refresh_switch", "empty_release", "not_stock",
                                  "stroke_refused", "no_down", "allocation_refusal", "pacing", "future_failure_kind"])
def test_producer_run_failure_kind_preserves_other_runs(tmp_path, kind):
    case = normal(tmp_path, repeats=2)
    case.plan["runs"].append(dict(case.plan["runs"][0], run="failed"))
    failure = {"kind": kind, "detail": {"repeat": 0}}
    case.meta["runs"].append(dict(case.meta["runs"][0], index=1, run="failed", valid=False, failure=failure, repeats_done=0))
    case.valid = False
    report = reduce(case.write())
    assert report["runs"][0]["status"] == "pass"
    failed = report["runs"][1]
    assert failed["status"] == "invalid"
    assert failed["failure_kind"] == kind
    assert any(kind in problem for problem in failed["issues"])
    assert kind in cli.report_html([report])


@pytest.mark.parametrize(("field", "value", "reason"), [("admission", "refused", "admission refused"),
                                                         ("admission", "unknown", "admission unknown"),
                                                         ("admission", True, "invalid admission"),
                                                         ("committed_strokes_delta", None, "None committed strokes"),
                                                         ("memory_refusals", 2, "memory refusals 2")])
def test_contact_end_admission_and_memory_refusals(tmp_path, field, value, reason):
    case = normal(tmp_path)
    case.events[0]["detail"][field] = value
    result = case.result()
    assert result["status"] == "invalid"
    assert any(reason in issue for issue in result["issues"])


def test_producer_pacing_is_per_repeat(tmp_path):
    case = normal(tmp_path, repeats=2)
    case.write()
    pacing = json.loads((tmp_path / "meta.json").read_text())["runs"][0]["pacing"]
    case.meta["runs"][0]["pacing"] = pacing
    assert case.result()["repeats"][1]["producer_pacing"] == pacing[1]
    pacing[1]["verdict"] = "sender late"
    result = case.result()
    assert result["status"] == "invalid"
    assert result["repeats"][0]["status"] == "pass"
    assert result["repeats"][1]["status"] == "invalid"
    assert any("sender late" in issue for issue in result["issues"])
    pacing[1]["verdict"] = None
    pacing[1]["sends"] += 1
    assert any("pacing differs" in issue for issue in case.result()["issues"])
    pacing.pop()
    assert any("cover each repeat" in issue for issue in case.result()["issues"])


def test_optional_plan_refresh_and_repeat_measurement(tmp_path):
    case = normal(tmp_path, repeats=2)
    del case.plan["refresh_hz"]
    case.repeat_refresh = {0: 59.6, 1: 60}
    result = case.result()
    assert result["status"] == "pass"
    assert result["refresh_hz_start"] == 59.6
    case.plan["refresh_hz"] = 60.1
    assert case.result()["status"] == "pass"
    case.plan["refresh_hz"] = 60.2
    result = case.result()
    assert result["status"] == "invalid"
    assert any("does not match plan" in issue for issue in result["issues"])
    del case.plan["refresh_hz"]
    case.repeat_refresh[1] = 61
    assert any("Run refresh mode changed" in issue for issue in case.result()["issues"])


def test_working_drawing_target_layer_is_reported(tmp_path):
    case = normal(tmp_path)
    case.plan["document"]["kind"] = "working"
    layer = {"layer": 17, "tool": "paint", "label": "Working paint"}
    case.meta["runs"][0].update(layer=17, tool="paint")
    case.event("target_layer", detail=layer)
    assert case.result()["target_layer"] == layer
    case.meta["runs"][0]["layer"] = 18
    report = reduce(case.write())
    assert report["runs"][0]["status"] == "invalid"
    assert "Working paint" in cli.report_html([report])


def test_failed_completion_reports_producer_error_even_if_meta_missing(tmp_path):
    out = tmp_path / "results"
    case = normal(out)
    case.write()
    done_path = out / "done.json"
    done = json.loads(done_path.read_text())
    done.update(valid=False, error="frames.csv: disk full")
    done_path.write_text(json.dumps(done))
    (out / "meta.json").unlink()
    with pytest.raises(ValueError, match="frames.csv: disk full"):
        launch.verify_results(out, case.plan, case.meta["build"])
    with pytest.raises(ValueError, match="frames.csv: disk full"):
        reduce(out)
    report = tmp_path / "report.html"
    cli.report(SimpleNamespace(directories=[tmp_path], out=report))
    assert "frames.csv: disk full" in report.read_text()


@pytest.mark.parametrize("debuggable", [True, False])
def test_android_apk_preflight_requires_debuggable(monkeypatch, tmp_path, debuggable):
    monkeypatch.setattr(launch.shutil, "which", lambda name: "aapt")
    badging = f"package: name='{launch.BENCH_APP_ID}'\n" + ("application-debuggable\n" if debuggable else "")
    monkeypatch.setattr(launch, "command", lambda *args, **kwargs: SimpleNamespace(stdout=badging))
    if debuggable:
        launch.verify_apk(tmp_path / "bench.apk", launch.BENCH_APP_ID)
    else:
        with pytest.raises(ValueError, match="debuggable for run-as"):
            launch.verify_apk(tmp_path / "bench.apk", launch.BENCH_APP_ID)


@pytest.mark.parametrize(("override", "expected"), [(None, "dev-perf"), ("release", "release")])
def test_web_build_defaults_to_actual_build_sh_profile(tmp_path, monkeypatch, override, expected):
    monkeypatch.delenv("CAPY_RUST_PROFILE", raising=False)
    if override:
        monkeypatch.setenv("CAPY_RUST_PROFILE", override)
    monkeypatch.setattr(cli, "resolve", lambda _: {"commit": "0123456789abcdef"})
    artifact = tmp_path / "site"
    artifact.mkdir()
    (artifact / "index.html").write_text("bench page")
    cli.build(SimpleNamespace(platform="web", build=tmp_path, artifact=None, commit="HEAD", profile=None, app_id=None))
    result = launch.build_receipt(tmp_path, "web")
    assert result["app_id"] == "art.capycanvas.web"
    assert result["profile"] == expected
    with pytest.raises(ValueError, match="Bench identity"):
        launch.create_build_receipt(tmp_path, "web", artifact, result["commit"], expected, launch.BENCH_APP_ID)


@pytest.mark.parametrize("profile", [False, True])
def test_plans_follow_up_only_missed_rows(tmp_path, monkeypatch, profile):
    plan = make_plan("tcl", "screen", brushes())
    missed, passed = plan["runs"][:2]
    monkeypatch.setattr(cli, "reductions", lambda _: [{"meta": {"plan": plan},
                                                       "runs": [dict(missed, status="miss"), dict(passed, status="pass")]}])
    args = cli.parse(["plans", "--kind", "screen", "--out", str(tmp_path), "--miss-results", str(tmp_path)]
                     + (["--profile"] if profile else []))
    cli.plans(args)
    followup = read_plan(tmp_path / "tcl-screen.json")
    assert followup["detail"] is True and followup["profile"] is profile
    assert followup["runs"] == [dict(missed, detail=True, profile=profile)]


def test_profile_requires_miss_results(tmp_path):
    args = cli.parse(["plans", "--kind", "screen", "--out", str(tmp_path), "--profile"])
    with pytest.raises(ValueError, match="requires --miss-results"):
        cli.plans(args)


def test_effective_recording_flags_match_the_plan(tmp_path):
    case = normal(tmp_path)
    case.plan["runs"][0].update(detail=False, profile=True)
    case.meta["runs"][0].update(detail=True, profile=True)
    assert case.result()["status"] == "pass"
    case.meta["runs"][0]["detail"] = False
    assert any("recording flags" in issue for issue in case.result()["issues"])


def test_installed_android_package_must_be_debuggable(tmp_path, monkeypatch):
    monkeypatch.setenv("ANDROID_SERIAL", "reserved-test-serial")
    monkeypatch.setattr(launch, "load_devices", lambda: SimpleNamespace(adb=lambda: "adb"))
    plan = make_plan("tcl", "screen", brushes()[:1])
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 4248, "h": 2832})
    build = {"artifact": "bench.apk", "app_id": launch.BENCH_APP_ID, "activity": launch.BENCH_ACTIVITY}
    calls = []
    def command(args, **kwargs):
        calls.append(tuple(args))
        return SimpleNamespace(returncode=0, stdout="pkgFlags=[ HAS_CODE ]")
    monkeypatch.setattr(launch, "command", command)
    with pytest.raises(ValueError, match="not debuggable"):
        launch.android(tmp_path / "plan.json", plan, build, tmp_path / "results", 60)
    assert calls == [("adb", "install", "-r", "bench.apk"), ("adb", "shell", "dumpsys", "package", launch.BENCH_APP_ID)]


@pytest.mark.parametrize(("kind", "run_id", "digest"), [("forwarded_launch", "", ""),
                                                        ("plan_refused", "", ""),
                                                        ("plan_refused", "", "a" * 64),
                                                        ("photo_refused", "parsed-run", "a" * 64)])
def test_refusal_receipt_without_plan_echo_reports_kind(tmp_path, kind, run_id, digest):
    out = tmp_path / "results"
    out.mkdir()
    (out / "done.json").write_text(json.dumps({"valid": False, "refusal": kind, "error": None, "run_id": run_id,
                                               "plan_sha256": digest}))
    (out / "meta.json").write_text(json.dumps({"schema": "capy-brush-bench/2", "refusal": kind, "runs": []}))
    with pytest.raises(ValueError, match=kind):
        launch.verify_results(out, {}, {})
    with pytest.raises(ValueError, match=kind):
        reduce(out)
    report = tmp_path / "report.html"
    cli.report(SimpleNamespace(directories=[tmp_path], out=report))
    assert kind in report.read_text()


@pytest.mark.parametrize("status", ["presented", "discarded", "failed"])
def test_missing_shown_callback_is_invalid_even_with_gpu_done(tmp_path, status):
    case = normal(tmp_path, shown=False)
    case.frames[0].update(shown_status="missing", status=status)
    result = case.result()
    assert result["status"] == "invalid"
    assert result["coverage"]["missing_shown"] == 1
    assert any("Missing shown presentation callback" in issue for issue in result["issues"])


def test_minimal_and_windows_unpaced_allow_empty_cpu_gpu_cells(tmp_path):
    case = normal(tmp_path, shown=False, repeats=2)
    case.plan.update(device="windows_laptop", target_device="windows_laptop", platform="windows", tier="low")
    case.meta["device"].update(platform="windows", timestamp_queries=False)
    for row in case.frames:
        row.update(render_cpu_ms=None, gpu_ms=None)
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["observation_source"] == "gpu_done"
    assert result["metrics"]["finish_ms"] == 38


def test_metal_submission_to_completion_is_elapsed_not_measured_gpu_time(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.plan.update(device="mac_mini", target_device="mac_mini", platform="macos", tier="top")
    case.meta["device"].update(platform="macos", timestamp_queries=False)
    case.stroke(0, 10 * SECOND, fresh_every=4, delay=60, finish=80)
    for row in case.frames:
        row.update(gpu_ms=None, submit_ns=row["shown_ns"] - 45 * MS)
    report = reduce(case.write())
    row = report["runs"][0]
    assert row["status"] == "miss", row["issues"]
    late = row["repeats"][0]["contact_rows"][0]["late"][0]
    assert late["submit_to_done_ms"] == 43
    assert late["gpu_ms"] is None and late["cause"] == "unknown"
    assert late["owner_ms"] == 3 and late["engine_ms"] == 2 and late["render_cpu_ms"] == 2
    assert "submit to GPU done 43" in cli.report_html([report])


def test_final_publication_before_lift_invalidates_run(tmp_path):
    case = normal(tmp_path, repeats=1)
    case.frames[1]["final_stroke"] = case.frames[1]["stroke"]
    result = case.result()
    assert result["status"] == "invalid"
    assert any("final_stroke publication precedes lift" in issue for issue in result["issues"])


def test_interim_boolean_terminal_schema_is_refused(tmp_path):
    case = normal(tmp_path, repeats=1)
    case.write()
    path = tmp_path / "frames.csv"
    lines = path.read_text().splitlines()
    lines[0] = lines[0].replace("final_stroke", "stroke_final")
    path.write_text("\n".join(lines) + "\n")
    with pytest.raises(ValueError, match="frames.csv missing final_stroke"):
        reduce(tmp_path)



def test_no_down_and_later_refusal_keep_contact_identity(tmp_path):
    case = Case(tmp_path, gesture="hatching", repeats=1, duration_ms=5300)
    for index in range(10):
        case.stroke(0, 10 * SECOND + index * 500 * MS, duration=400, step=16)
    for contact in case.events:
        contact["detail"].update(admission="unknown", stroke=None, input_events_delta=None, committed_strokes_delta=None)
    case.events[0]["detail"]["memory_refusals"] = None
    case.events[2]["detail"].update(admission="refused", refusal="LockedLayer")
    failure = {"kind": "no_down", "detail": {"contact": "0"}}
    case.meta["runs"][0].update(valid=False, failure=failure, repeats_done=0)
    case.valid = False
    result = case.result()
    assert result["status"] == "invalid" and result["failure_kind"] == "no_down"
    contacts = result["repeats"][0]["contact_rows"]
    assert contacts[0]["admission"] == "unknown" and contacts[0]["refusal"] is None
    assert contacts[1]["admission"] == "unknown" and contacts[1]["refusal"] is None
    assert contacts[2]["admission"] == "refused" and contacts[2]["refusal"] == "LockedLayer"
    assert all(contact["fresh_updates"] == 0 for contact in contacts)
    assert any("Contact 2: stroke refusal LockedLayer" in issue for issue in result["issues"])
    assert not any("Contact 0: stroke refusal LockedLayer" in issue for issue in result["issues"])


def test_heat_after_run_start_is_measured_and_reported(tmp_path):
    case = normal(tmp_path)
    case.meta["runs"][0].update(thermal_start="light", thermal_end="severe")
    case.repeat_thermal = {0: "light", 1: "moderate", 2: "severe"}
    report = reduce(case.write())
    result = report["runs"][0]
    assert result["status"] == "pass", result["issues"]
    assert result["thermal_repeats"] == ["light", "moderate", "severe"]
    assert [repeat["thermal_start"] for repeat in result["repeats"]] == result["thermal_repeats"]
    assert "repeat states light, moderate, severe" in cli.report_html([report])
    case.meta["runs"][0]["thermal_repeats"] = ["light", "light", "severe"]
    result = case.result()
    assert result["status"] == "invalid"
    assert result["repeats"][1]["status"] == "invalid"
    assert any("thermal differs from repeat_begin" in issue for issue in result["issues"])


def test_rebuild_keeps_structured_checkpoint_layer_content_receipt(tmp_path):
    case = normal(tmp_path, repeats=2)
    detail = {"expected": {"checkpoint": 13, "layer": 17, "content": 19},
              "found": {"checkpoint": 13, "layer": 18, "content": 20}}
    case.event("rebuild", repeat=1, detail=detail)
    report = reduce(case.write())
    result = report["runs"][0]
    assert result["status"] == "pass", result["issues"]
    assert result["rebuild_events"][0]["detail"] == detail
    assert "Drawing rebuilds" in cli.report_html([report])
    for kind in ("prime_undo", "undo_mismatch"):
        case.meta["runs"][0].update(valid=False, failure={"kind": kind, "detail": detail})
        case.valid = False
        result = case.result()
        assert result["status"] == "invalid"
        assert result["failure_kind"] == kind
        assert result["run_record"]["failure"]["detail"] == detail


def test_first_append_error_survives_incomplete_results(tmp_path):
    case = normal(tmp_path)
    case.write()
    (tmp_path / "meta.json").write_text("{\n")
    done = json.loads((tmp_path / "done.json").read_text())
    done.update(valid=False, error="events.jsonl: first append failed")
    (tmp_path / "done.json").write_text(json.dumps(done))
    with pytest.raises(ValueError, match="events.jsonl: first append failed"):
        reduce(tmp_path)
    with pytest.raises(ValueError, match="events.jsonl: first append failed"):
        launch.verify_results(tmp_path, case.plan, case.meta["build"])


def test_coalesced_finals_use_numeric_watermark_and_empty_is_none(tmp_path):
    case = Case(tmp_path, repeats=1, gesture="flicks", duration_ms=2250)
    for i in range(6):
        case.stroke(0, 10 * SECOND + i * 375 * MS, duration=250, step=10, finish=40)
    for row in case.frames:
        row["stroke"] = str(int(row["stroke"]) - 991)
        if row["final_stroke"]:
            row["final_stroke"] = str(int(row["final_stroke"]) - 991)
    for event in case.events:
        event["detail"]["stroke"] = str(int(event["detail"]["stroke"]) - 991)
    next(row for row in case.frames if row["final_stroke"] == "9")["final_stroke"] = ""
    next(row for row in case.frames if row["final_stroke"] == "14")["final_stroke"] = ""
    result = case.result()
    contacts = result["repeats"][0]["contact_rows"]
    assert contacts[0]["finish_ms"] == 415
    assert contacts[1]["finish_ms"] == 40
    assert contacts[-1]["finish_ms"] is None
    assert "Contact 5: missing final_stroke publication" in result["misses"]


def test_linux_chrome_smoke_plan_is_a_distinct_host(tmp_path):
    plan = make_plan("chrome_linux", "screen", brushes()[:1], refresh=60)
    assert plan["platform"] == "web" and plan["target_device"] == "linux"
    path = write_plan(tmp_path / "web-smoke.json", plan)
    assert read_plan(path) == plan


def test_report_names_global_setup_failure_without_run_record(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.meta["runs"] = []
    case.valid = False
    case.write()
    events = [dict(run=None, repeat=None, kind=kind, t_ns=i, detail=detail) for i, (kind, detail) in enumerate([
        ("bench_begin", {"run_id": case.plan["run_id"]}), ("add_layer", {"layers": 3}),
        ("thermal", {"from": "light", "to": "none"}), ("bench_end", {"valid": False})])]
    (tmp_path / "events.jsonl").write_text("".join(json.dumps(event) + "\n" for event in events))
    report = reduce(tmp_path)
    assert report["runs"][0]["status"] == "invalid"
    assert "Producer collection failed: add_layer: {'layers': 3}" in report["issues"]
    assert "add_layer" in cli.report_html([report])

def test_parent_report_separates_diagnostics_from_measurement_pool(tmp_path):
    measured = normal(tmp_path / "measured", repeats=1)
    assert measured.result()["status"] == "pass"
    for mode in ("profile", "detail"):
        diagnostic = Case(tmp_path / mode, repeats=1)
        diagnostic.stroke(0, 10 * SECOND, fresh_every=8)
        for record in (diagnostic.plan["runs"][0], diagnostic.meta["runs"][0]):
            record.update(detail=True, profile=mode == "profile")
        diagnostic.meta["runs"][0]["thermal_start"] = "light"
        diagnostic.repeat_thermal[0] = "light"
        result = diagnostic.result()
        assert result["status"] == "miss", result["issues"]
    functional = normal(tmp_path / "functional", repeats=1)
    functional.plan.update(device="chrome_linux", target_device="linux", platform="web", tier="top")
    functional.meta["device"]["platform"] = "web"
    functional.meta["build"]["app_id"] = launch.WEB_APP_ID
    assert not reduce(functional.write())["issues"]

    output = tmp_path / "report.html"
    cli.report(SimpleNamespace(directories=[tmp_path], out=output))
    page = output.read_text()
    facts, rest = page.split('<div class="table-wrap">', 1)
    heatmap = rest.split("</div>", 1)[0]
    assert '<td class="pass"' in heatmap
    assert '<td class="miss"' not in heatmap
    assert "chrome_linux" not in facts + heatmap
    assert "repeat states light" not in facts
    diagnostic_section = page.split("<h2>Functional and diagnostic runs</h2>", 1)[1]
    for mode in ("profile", "detail", "functional"):
        assert str(tmp_path / mode) in diagnostic_section
        assert f" · {mode}" in diagnostic_section

    cli.report(SimpleNamespace(directories=[tmp_path / "profile", tmp_path / "functional"], out=output))
    assert '<div class="table-wrap">' not in output.read_text()


def test_real_t8_v2_profile_receipt(tmp_path):
    fixture = Path(__file__).with_name("fixtures") / "brush-bench-t8-v2-dc17.zip"
    with ZipFile(fixture) as archive:
        archive.extractall(tmp_path)
    out = tmp_path / "results"
    plan = json.loads((tmp_path / "effective-plan.json").read_text())
    build = json.loads((tmp_path / "bench-build.json").read_text())
    launch.verify_results(out, plan, build)
    report = reduce(out)
    assert report["done"]["valid"] is True
    assert report["done"]["frames"] == 95
    assert report["done"]["samples"] == 366
    assert report["meta"]["build"]["commit"].startswith("dc1749f6f")
    assert report["meta"]["device"]["phases_unavailable"] is True
    assert "ink_from_ns" in (out / "frames.csv").read_text().splitlines()[0].split(",")
    assert not report["issues"]
    run = report["runs"][0]
    assert run["run_record"]["profile"] is True
    assert run["observation_source"] == "gpu_done"
    assert not run["repeats"][0]["integrity_issues"]
    contacts = run["repeats"][0]["contact_rows"]
    assert len(contacts) == 6
    assert all(contact["admission"] == "admitted" and contact["finish_ms"] is not None for contact in contacts)


@pytest.mark.parametrize("app_id", [launch.BENCH_APP_ID, "art.capycanvas", "art.capycanvas.editor"])
def test_android_clear_failure_or_nonbench_identity_stops_before_staging(tmp_path, monkeypatch, app_id):
    monkeypatch.setenv("ANDROID_SERIAL", "reserved-test-serial")
    monkeypatch.setattr(launch, "load_devices", lambda: SimpleNamespace(adb=lambda: "adb"))
    plan = make_plan("tcl", "screen", brushes()[:1])
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 4248, "h": 2832})
    build = {"artifact": "bench.apk", "app_id": app_id, "activity": launch.BENCH_ACTIVITY}
    calls = []

    def command(args, **kwargs):
        calls.append(tuple(args))
        stdout = "Failure" if args[2:4] == ["pm", "clear"] else "pkgFlags=[ DEBUGGABLE ]"
        return SimpleNamespace(returncode=0, stdout=stdout, stderr="")

    monkeypatch.setattr(launch, "command", command)
    if app_id == launch.BENCH_APP_ID:
        with pytest.raises(RuntimeError, match="Could not clear private Android bench data"):
            launch.android(tmp_path / "plan.json", plan, build, tmp_path / "results", 60)
        assert calls[-1] == ("adb", "shell", "pm", "clear", launch.BENCH_APP_ID)
    else:
        with pytest.raises(ValueError, match="dedicated bench application ID"):
            launch.android(tmp_path / "plan.json", plan, build, tmp_path / "results", 60)
        assert not calls
    assert not (tmp_path / "effective-plan.json").exists()


@pytest.mark.parametrize("installed", [False, True])
def test_apple_reinstalls_only_the_private_bench_app_before_staging(tmp_path, monkeypatch, installed):
    plan = make_plan("ipad_m4", "screen", brushes()[:1])
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 9504, "h": 6336})
    monkeypatch.setenv("CAPY_APPLE_DEVICE_ID", "reserved-id")
    monkeypatch.setenv("CAPY_APPLE_DEVICE_MODEL", "iPad16,6")
    build = {"artifact": "CapyCanvasBench.app", "app_id": launch.BENCH_APP_ID}
    calls = []

    def command(args, **kwargs):
        args = list(map(str, args))
        calls.append(args)
        if args[3:5] == ["info", "apps"]:
            apps = [{"bundleIdentifier": "art.capycanvas.CapyCanvas"}, {"bundleIdentifier": "art.capycanvas.editor"}]
            if installed:
                apps.append({"bundleIdentifier": launch.BENCH_APP_ID})
            Path(args[-1]).write_text(json.dumps({"result": {"apps": apps}}))
        if args[3:5] == ["copy", "to"]:
            raise RuntimeError("staging boundary")
        return SimpleNamespace(returncode=0, stdout="", stderr="")

    monkeypatch.setattr(launch, "command", command)
    with pytest.raises(RuntimeError, match="staging boundary"):
        launch.apple(tmp_path / "plan.json", plan, build, tmp_path / "results", 60)
    assert [call[3:5] for call in calls] == ([["info", "apps"], ["uninstall", "app"], ["install", "app"], ["copy", "to"]]
                                              if installed else [["info", "apps"], ["install", "app"], ["copy", "to"]])
    if installed:
        assert calls[1][-1] == launch.BENCH_APP_ID


@pytest.mark.parametrize(("device", "platform"), [("linux", "linux"), ("windows_laptop", "win32"), ("mac_mini", "darwin")])
def test_desktop_launch_has_a_fresh_home_per_plan(tmp_path, monkeypatch, device, platform):
    plan = make_plan(device, "screen", brushes()[:1], refresh=60)
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 9504, "h": 6336})
    artifact = tmp_path / "bench.app"
    build = {"artifact": str(artifact), "app_id": launch.BENCH_APP_ID}
    if platform == "darwin":
        (artifact / "Contents").mkdir(parents=True)
        (artifact / "Contents/Info.plist").write_bytes(plistlib.dumps({"CFBundleExecutable": "bench"}))
    homes = []

    def desktop_process(argv, env, produced, out, plan, build, timeout):
        home = Path(env["HOME"])
        assert home.is_relative_to(tmp_path)
        assert list(home.iterdir()) == [home / "Documents"]
        assert Path(env["CAPY_STORAGE_DIR"]).is_relative_to(home)
        for key in ("XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"):
            assert Path(env[key]).is_relative_to(home)
        if platform == "darwin":
            assert produced == home / "Documents/capy-bench/mock-run"
            assert env["CFFIXED_USER_HOME"] == str(home)
        elif platform == "win32":
            assert env["USERPROFILE"] == str(home)
            assert Path(env["APPDATA"]).is_relative_to(home)
            assert Path(env["LOCALAPPDATA"]).is_relative_to(home)
        (home / "Documents" / "stale").touch()
        homes.append(home)

    monkeypatch.setattr(launch.sys, "platform", platform)
    monkeypatch.setattr(launch, "desktop_process", desktop_process)
    for _ in range(2):
        launch.LAUNCH[plan["platform"]](tmp_path / "plan.json", plan, build, tmp_path / "results", 60)
    assert homes[0] != homes[1]
    assert all(not home.exists() for home in homes)


@pytest.mark.parametrize("locked", [False, True])
def test_linux_chrome_functional_launcher_uses_one_gpu_test_lock(tmp_path, monkeypatch, locked):
    plan = make_plan("chrome_linux", "screen", brushes()[:1], refresh=60)
    plan.update(run_id="mock-run", document={"kind": "blank", "w": 9504, "h": 6336})
    monkeypatch.setattr(launch.sys, "platform", "linux")
    monkeypatch.setenv("CAPY_GPU_ALLOW_DISPLAY", "1")
    monkeypatch.delenv("CAPY_GPU_LOCKED", raising=False)
    monkeypatch.delenv("CAPY_BENCH_GPU", raising=False)
    if locked:
        monkeypatch.setenv("CAPY_GPU_LOCKED", "f1:00.0")
        monkeypatch.setenv("CAPY_BENCH_GPU", "f1:00.0")
    calls = []
    monkeypatch.setattr(launch, "command", lambda argv, **kwargs: calls.append((argv, kwargs)))
    monkeypatch.setattr(launch, "verify_results", lambda *args: None)
    launch.web(tmp_path / "plan.json", plan, {"artifact": "site"}, tmp_path / "results", 60)
    argv, kwargs = calls[0]
    if locked:
        assert argv[0] != launch.GPU_PICK
    else:
        assert argv[:4] == [launch.GPU_PICK, "run", "test", "--"]
    assert kwargs["env"]["CAPY_GPU_ALLOW_DISPLAY"] == "1"


def test_private_macos_home_preserves_partial_producer_files_on_failure(tmp_path, monkeypatch):
    produced = tmp_path / "private-home/Documents/capy-bench/run"
    produced.mkdir(parents=True)
    (produced / "events.jsonl").write_text("partial producer evidence")
    out = tmp_path / "results"

    def timeout(*args):
        raise TimeoutError("Bench did not write done.json")

    monkeypatch.setattr(launch.subprocess, "Popen", lambda *args, **kwargs: SimpleNamespace(poll=lambda: 0, wait=lambda **kw: 0))
    monkeypatch.setattr(launch, "poll_done", timeout)
    monkeypatch.setattr(launch, "verify_results", lambda *args: pytest.fail("No completed receipt"))
    with pytest.raises(TimeoutError, match="Bench did not write done.json"):
        launch.desktop_process(["bench"], {}, produced, out, {}, {}, 60)
    assert (out / "events.jsonl").read_text() == "partial producer evidence"


@pytest.mark.parametrize("status", ["failed", "discarded"])
def test_attempt_without_ink_does_not_settle_until_success(tmp_path, status):
    case = normal(tmp_path, repeats=1)
    final = case.frames[-1]
    stroke, mark, time = final["stroke"], final["ink_through_ns"], final["shown_ns"]
    final.update(status=status, stroke="0", ink_through_ns=0, final_stroke="", canvas_update=0,
                 shown_status="none", shown_ns=None)
    case.frame(0, stroke, mark, time + 20 * MS, final_stroke=stroke)
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["coverage"][status] == 1
    assert result["coverage"]["confirmed_fraction"] == 1
    assert result["metrics"]["finish_ms"] == 60
    assert result["fresh_updates"] == 130
    assert result["repeats"][0]["contact_rows"][0]["missing_indices"] == []


@pytest.mark.parametrize("shown", [True, False])
def test_settled_final_uses_receipt_time_without_increasing_paint_rate(tmp_path, shown):
    case = normal(tmp_path, repeats=1, shown=shown)
    before = case.result()
    final = case.frames[-1]
    final.update(status="settled", stroke="0", ink_through_ns=0, canvas_update=0,
                 submit_ns=case.samples[-1]["sent_ns"] + 25 * MS, handoff_ns=None,
                 gpu_done_ns=None, shown_ns=None, shown_status="none", owner_ms=None,
                 engine_ms=None, render_cpu_ms=None, gpu_ms=None, phases="")
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    assert result["coverage"]["settled"] == 1
    assert result["metrics"]["finish_ms"] == 25
    assert result["observation_source"] == ("shown" if shown else "gpu_done")
    assert result["fresh_updates"] == before["fresh_updates"]
    assert result["completed_updates"] == before["completed_updates"]
    assert result["metrics"]["lag_p95_ms"] == before["metrics"]["lag_p95_ms"]


def test_unpainted_tail_excludes_only_the_confirmed_uncovered_samples(tmp_path):
    case = normal(tmp_path, repeats=1)
    stroke = case.frames[0]["stroke"]
    final = case.frames[-1]
    removed = case.frames[-4:-1]
    case.frames = case.frames[:-4] + [final]
    final.update(stroke="0", ink_through_ns=0, canvas_update=0)
    before = case.result()
    contact = before["repeats"][0]["contact_rows"][0]
    assert before["status"] == "miss"
    assert contact["missing_indices"] == [127, 128, 129]
    assert not before["verdicts"]["lag_p95_ms"]

    tail = case.frame(0, stroke, removed[-2]["ink_through_ns"], case.samples[-1]["sent_ns"],
                      status="unpainted", canvas_update=0, final_stroke="", ink_from_ns=removed[0]["ink_through_ns"],
                      submit_ns=case.samples[-1]["sent_ns"],
                      handoff_ns=None, gpu_done_ns=None, shown_ns=None, shown_status="none",
                      owner_ms=None, engine_ms=None, render_cpu_ms=None, gpu_ms=None, phases="")
    partial = case.result()
    assert partial["repeats"][0]["contact_rows"][0]["missing_indices"] == [129]
    tail["ink_through_ns"] = removed[-1]["ink_through_ns"]
    tail["ink_from_ns"] = removed[1]["ink_through_ns"]
    result = case.result()
    assert result["repeats"][0]["contact_rows"][0]["missing_indices"] == [127]
    tail["ink_from_ns"] = removed[0]["ink_through_ns"]
    result = case.result()
    assert result["status"] == "pass", result["issues"]
    after = result["repeats"][0]["contact_rows"][0]
    assert after["missing_indices"] == []
    assert after["lag_ms"] == contact["lag_ms"]
    assert after["fresh_updates"] == contact["fresh_updates"]
    assert after["completed_updates"] == contact["completed_updates"]
    assert after["moving_s"] == contact["moving_s"]
    assert result["coverage"]["unpainted"] == 1
    assert result["coverage"]["confirmed_fraction"] == 1


def test_marker_pass_gpu_time_without_phase_breakdown(tmp_path):
    case = Case(tmp_path, repeats=1)
    case.plan.update(device="mac_mini", target_device="mac_mini", platform="macos", tier="top")
    case.meta["device"].update(platform="macos", timestamp_queries=True, phases_unavailable=True)
    case.stroke(0, 10 * SECOND, fresh_every=4, delay=60, finish=80)
    for row in case.frames:
        row.update(gpu_ms=8, phases="")
    report = reduce(case.write())
    row = report["runs"][0]
    assert row["status"] == "miss", row["issues"]
    assert not row["repeats"][0]["integrity_issues"]
    late = row["repeats"][0]["contact_rows"][0]["late"][0]
    assert late["gpu_ms"] == 8 and late["phases"] == ""
    assert "GPU phase timings unavailable on this device." in cli.report_html([report])


def test_unpainted_tail_never_covers_another_strokes_missing_sample(tmp_path):
    case = Case(tmp_path, repeats=1, gesture="flicks", duration_ms=2250)
    for i in range(6):
        case.stroke(0, 10 * SECOND + i * 375 * MS, duration=250, step=10)
    removed = []
    for stroke in ("1000", "1001"):
        frames = [row for row in case.frames if row["stroke"] == stroke]
        removed.append(frames[-2])
        case.frames.remove(frames[-2])
        frames[-1].update(stroke="0", ink_through_ns=0, canvas_update=0)
    tail_sample = removed[1]["ink_through_ns"]
    new_id = max(row["present_id"] for row in case.frames) + 1
    case.frame(0, "1001", tail_sample, tail_sample - MS, status="unpainted",
               present_id=new_id, canvas_update=0, final_stroke="", ink_from_ns=tail_sample,
               submit_ns=tail_sample - MS, handoff_ns=None,
               gpu_done_ns=None, shown_ns=None, shown_status="none", phases="", gpu_ms=None)
    result = case.result()
    first, second = result["repeats"][0]["contact_rows"][:2]
    assert first["missing_indices"] == [24]
    assert second["missing_indices"] == []
    assert not result["repeats"][0]["integrity_issues"]

def test_unpainted_without_span_start_is_a_schema_error(tmp_path):
    case = normal(tmp_path, repeats=1)
    last_move = case.samples[-2]["time_ns"]
    case.frame(0, "1000", last_move, case.samples[-1]["sent_ns"],
               status="unpainted", canvas_update=0, ink_from_ns=None, shown_status="none")
    with pytest.raises(ValueError, match="unpainted row missing ink_from_ns"):
        case.result()


def test_unpainted_span_start_must_be_a_real_sample_in_its_stroke(tmp_path):
    case = normal(tmp_path, repeats=1)
    last_move = case.samples[-2]["time_ns"]
    tail = case.frame(0, "1000", last_move, case.samples[-1]["sent_ns"],
                      status="unpainted", canvas_update=0, ink_from_ns=last_move - 1,
                      shown_status="none")
    result = case.result()
    assert result["status"] == "invalid"
    assert any("Unpainted span start does not identify" in issue for issue in result["issues"])
    tail["ink_from_ns"] = last_move + 1
    result = case.result()
    assert result["status"] == "invalid"
    assert any("Invalid unpainted tail receipt" in issue for issue in result["issues"])

@pytest.mark.parametrize("unpainted", [False, True])
def test_legacy_v2_header_without_span_column(tmp_path, unpainted):
    case = normal(tmp_path, repeats=1)
    if unpainted:
        last_move = case.samples[-2]["time_ns"]
        case.frame(0, "1000", last_move, case.samples[-1]["sent_ns"],
                   status="unpainted", canvas_update=0, ink_from_ns=last_move, shown_status="none")
    case.write()
    path = tmp_path / "frames.csv"
    with path.open(newline="") as stream:
        reader = csv.DictReader(stream)
        fields = [key for key in reader.fieldnames if key != "ink_from_ns"]
        rows = list(reader)
    with path.open("w", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(rows)
    if unpainted:
        with pytest.raises(ValueError, match="unpainted row missing ink_from_ns"):
            reduce(tmp_path)
    else:
        assert reduce(tmp_path)["runs"][0]["status"] == "pass"


def test_preview_bias_and_visible_feedback_labels_apply_to_every_run(tmp_path):
    case = normal(tmp_path / "pass", repeats=1)
    missed = Case(tmp_path / "miss", repeats=1)
    missed.stroke(0, 10 * SECOND, fresh_every=8)
    reports = [reduce(case.write()), reduce(missed.write())]
    assert reports[0]["runs"][0]["status"] == "pass"
    assert reports[1]["runs"][0]["status"] == "miss"
    for report in reports:
        row = report["runs"][0]
        assert row["first_ink_basis"] == "visible feedback"
        assert row["preview_biased"] is True
        assert set(row["preview_biased_metrics"]) == {"lag_p95_ms", "fresh_per_s", "gap_p99_ms"}
        assert row["real_sample_latency_certified"] is False
    html = cli.report_html(reports)
    assert "Visible feedback (first ink)" in html
    assert "Lag p95 (possibly preview-biased)" in html
    assert "Fresh/s (possibly preview-biased)" in html
    assert "Gap p99 (possibly preview-biased)" in html
    assert "Real-sample latency certification is unavailable." in html

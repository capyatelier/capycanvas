import json
import tempfile
import unittest
from pathlib import Path

import bench_analyze
import bench_windows

FREQ = 10_000_000
CANVAS, UI, POPUP = "0xA", "0xB", "0xC"
DEVICE = {"tier": "low", "refresh_hz": 60}
BUILD = {"label": "before", "commit": "abc"}


def ticks(ms):
    return ms * FREQ // 1000


def phase(begin_ms, end_ms):
    return {"begin_qpc": ticks(begin_ms), "end_qpc": ticks(end_ms), "count": 1}


def presentmon(rows):
    lines = ["CPUStartQPC,SwapChainAddress,MsUntilDisplayed"]
    lines += [f"{ticks(start_ms)},{chain},{'NA' if until is None else until}" for start_ms, chain, until in rows]
    return "﻿" + "\n".join(lines) + "\n"


def write_pass(directory, rows, menus=(), composed=False):
    phases = {"qpc_freq": FREQ, "startup": {"launch_qpc": ticks(0), "window_qpc": ticks(200), "ready_qpc": ticks(3000)},
              "pen1": phase(5000, 6000), "pan": phase(7000, 8000), "hover": phase(9000, 10000),
              "menu": [{"click_qpc": ticks(click), "settled_qpc": ticks(click + 600)} for click in menus],
              "resize": [{"size": "1280x800", "right_black": "0/40", "bottom_black": "0/40"}], "injection_failures": "0 first: "}
    (directory / "phases.json").write_text(json.dumps(phases))
    (directory / "presentmon.csv").write_text(presentmon(rows))
    (directory / "presentation-probe-1-1.json").write_text(json.dumps({"ready_qpc_ns": str(3_000_000_000), "adapter": "Test GPU", "present_mode": "Immediate"}))
    (directory / "latency-1-1-input.csv").write_text("sequence,sample_ns,arrival_ns,phase\n7,5010000000,5011000000,2\n8,5020000000,5021000000,2\n")
    (directory / "latency-1-1-consumed.csv").write_text("sequence,frame\n7,1\n8,2\n")
    columns = "frame,acquire_start_ns,acquired_ns,render_start_ns,render_end_ns,last_present"
    (directory / "latency-1-1-frames.csv").write_text(f"{columns}\n1,0,0,0,5016000000,1\n2,0,0,0,5030000000,2\n")


def steady(chain, begin_ms, end_ms, every_ms, until=4.0):
    return [(at, chain, until) for at in range(begin_ms, end_ms, every_ms)]


SEPARATE = steady(CANVAS, 5000, 6000, 10) + steady(CANVAS, 7000, 8000, 10) + steady(UI, 9000, 10000, 20) + [(2000, UI, None)]
COMPOSED = steady(CANVAS, 5000, 6000, 10) + steady(CANVAS, 7000, 8000, 10) + steady(CANVAS, 9000, 10000, 20)


class BenchWindowsTests(unittest.TestCase):
    def convert(self, rows, **options):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        raw, out = Path(scratch.name, "raw"), Path(scratch.name, "pass-1")
        raw.mkdir()
        write_pass(raw, rows, **options)
        info = bench_windows.convert_pass(raw, out, BUILD, 1, DEVICE)
        frames = [json.loads(line) for line in (out / "frames.jsonl").read_text().splitlines()]
        return info, frames, out

    def test_presentmon_rows_keep_their_display_time_and_drop_malformed_lines(self):
        rows = bench_windows.parse_presentmon(presentmon([(100, CANVAS, 4.0), (200, CANVAS, None)]) + "truncated\n", FREQ)
        self.assertEqual(rows, [{"chain": CANVAS, "start_ns": 100_000_000, "shown_ns": 104_000_000},
                                {"chain": CANVAS, "start_ns": 200_000_000, "shown_ns": None}])

    def test_each_chain_lands_on_the_surface_it_presents(self):
        _, frames, _ = self.convert(SEPARATE + [(9500, POPUP, 6.0)], menus=[])
        surfaces = {surface: sum(row["surface"] == surface for row in frames) for surface in ("canvas", "window", "popup")}
        self.assertEqual(surfaces, {"canvas": 200, "window": 250, "popup": 1})

    def test_a_composed_window_has_one_chain_for_canvas_and_window(self):
        _, frames, _ = self.convert(COMPOSED)
        self.assertEqual(sum(row["surface"] == "canvas" for row in frames), sum(row["surface"] == "window" for row in frames))

    def test_pass_json_reads_back_through_the_shared_analyzer(self):
        popup = [(10_030, POPUP, 20.0)]
        info, _, out = self.convert(SEPARATE + popup, menus=[10_000])
        self.assertEqual((info["host"], info["adapter"], info["tier"]), ("windows", "Test GPU", "low"))
        _, steps = bench_analyze.read_pass(out)
        pen, pan, hover, menu = (steps[name]["metrics"] for name in ("draw.pen", "nav.pan", "ui.hover", "ui.open"))
        self.assertAlmostEqual(statistic(pen["fps"]), 100, delta=2)
        self.assertAlmostEqual(statistic(pan["fps"]), 100, delta=2)
        self.assertAlmostEqual(statistic(hover["fps"]), 50, delta=2)
        self.assertAlmostEqual(statistic(menu["latency_ms"]), 50, delta=1)
        self.assertAlmostEqual(statistic(steps["launch"]["metrics"]["cold_latency_ms"]), 3000, delta=1)
        self.assertEqual(sorted(pen["input_to_present_p50_ms"]["samples"]), [6, 10])

    def test_a_pass_that_stopped_early_is_an_error_the_analyzer_reports(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        raw = Path(scratch.name, "raw")
        raw.mkdir()
        write_pass(raw, SEPARATE)
        phases = json.loads((raw / "phases.json").read_text())
        del phases["pen1"]
        (raw / "phases.json").write_text(json.dumps(phases))
        with self.assertRaisesRegex(ValueError, "stopped before pen1"):
            bench_windows.convert_pass(raw, Path(scratch.name, "pass-1"), BUILD, 1, DEVICE)
        bench_windows.fail_pass(Path(scratch.name, "pass-1"), BUILD, 1, DEVICE, "stopped before pen1")
        _, steps = bench_analyze.read_pass(Path(scratch.name, "pass-1"))
        self.assertEqual((steps["launch"]["status"], steps["launch"]["reason"]), ("error", "stopped before pen1"))

    def test_a_menu_that_shows_no_popup_adds_no_latency_step(self):
        info, _, _ = self.convert(SEPARATE, menus=[10_000])
        self.assertNotIn("ui.open", [step["id"] for step in info["steps"]])


def statistic(metric):
    return bench_analyze.statistic(metric["kind"], metric["samples"])


if __name__ == "__main__":
    unittest.main()

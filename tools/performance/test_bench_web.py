import json
from pathlib import Path
import tempfile
import types
import unittest
from unittest.mock import patch

import bench_analyze
import bench_web


def raw(acquires=None, submits=None, errors=None):
    return {"ready_ms": 5200, "viewport": {"width": 1200, "height": 680, "ratio": 2, "visible": "visible"}, "errors": errors or [],
            "phases": [{"id": "draw.pen", "begin_ms": 1000.0, "end_ms": 3000.0, "task_seconds": 1.0, "wall_seconds": 2.0},
                       {"id": "nav.pan", "begin_ms": 4000.0, "end_ms": 6000.0, "task_seconds": 0.5, "wall_seconds": 2.0}],
            "acquires": acquires if acquires is not None else [["ctk-content", 1000.0 + 16 * index] for index in range(125)] + [["ctk-ui", 4000.0 + 16 * index] for index in range(125)],
            "submits": submits if submits is not None else [[1000.0 + 16 * index, 1000.0 + 16 * index + 8] for index in range(125)]}


class SummarizeTest(unittest.TestCase):
    def test_every_canvas_acquire_after_the_first_motion_is_a_frame(self):
        launch = [["ctk-content", 10.0], ["ctk-content", 20.0]]
        _, frames = bench_web.summarize(raw(launch + raw()["acquires"]))
        self.assertEqual(len(frames), 250)
        self.assertEqual(frames[0], {"t_ns": 1_000_000_000, "surface": "canvas"})
        self.assertEqual({row["surface"] for row in frames}, {"canvas"})

    def test_a_step_carries_its_window_and_page_metrics(self):
        steps, _ = bench_web.summarize(raw())
        pen = steps[0]
        self.assertEqual((pen["id"], pen["status"], pen["begin_ns"], pen["end_ns"]), ("draw.pen", "ok", 1_000_000_000, 3_000_000_000))
        self.assertEqual(pen["motion"], [{"begin_ns": 1_000_000_000, "end_ns": 3_000_000_000}])
        self.assertEqual(pen["reported"]["main_busy_pct"]["samples"], [50.0])
        self.assertEqual(pen["reported"]["submit_to_done_p50_ms"]["samples"], [8.0] * 125)
        self.assertEqual(pen["reported"]["submit_to_done_p99_ms"]["kind"], "p99")

    def test_submits_outside_a_window_do_not_count_toward_it(self):
        steps, _ = bench_web.summarize(raw(submits=[[999.0, 1009.0], [1500.0, 1510.0], [3500.0, 3510.0]]))
        self.assertEqual(steps[0]["reported"]["submit_to_done_p50_ms"]["samples"], [10.0])
        self.assertNotIn("submit_to_done_p50_ms", steps[1]["reported"])

    def test_the_analyzer_reads_the_pass_it_is_given(self):
        with tempfile.TemporaryDirectory() as directory:
            for label in ("a", "b"):
                output = Path(directory) / "web" / label / "pass-1"
                output.mkdir(parents=True)
                entry = {"commit": "c" * 40, "wasm_sha256": "ab" * 32, "profile": "dev-perf", "pass": 1}
                bench_web.record_pass(output, raw(), entry, "web", bench_web.LINUX)
            (Path(directory) / "run.json").write_text(json.dumps({"versions": ["a", "b"], "devices": {"web": {}}, "date": "2026-12-07"}))
            info = json.loads((Path(directory) / "web/a/pass-1/pass.json").read_text())
            self.assertEqual((info["tier"], info["refresh_hz"], info["frames_evidence"], info["ready_ms"]), ("low", 60.0, "swapchain acquires", 5200))
            summary = bench_analyze.analyze_run(Path(directory))
            pen = summary["devices"]["web"]["steps"]["draw.pen"]["metrics"]
            self.assertAlmostEqual(pen["fps"]["versions"]["a"]["value"], 62.5, delta=1)
            self.assertEqual(pen["main_busy_pct"]["versions"]["b"]["value"], 50.0)
            self.assertEqual(pen["fps"]["versions"]["a"]["evidence"], "swapchain acquires")
            self.assertIn("draw.pen", bench_analyze.format_table(summary))


class CommandTest(unittest.TestCase):
    def test_a_linux_pass_runs_the_driver_directly(self):
        node = bench_web.node_command("linux", "/site", "/out")
        self.assertEqual(bench_web.pass_command("linux", node), node)
        self.assertEqual(node[1:], [str(bench_web.TOOLS / "bench-web.mjs"), "--site", "/site", "--output", "/out", "--host", "linux"])

    def test_an_android_pass_runs_under_the_device_lock_with_the_reserved_ports(self):
        command = bench_web.pass_command("android", bench_web.node_command("android", "/site", "/out"), "movinkpad11")
        self.assertEqual(command[1:5], [str(bench_web.DEVICES_TOOL), "run", "movinkpad11", "--"])
        script = command[7]
        self.assertIn("mWakefulness=Awake", script)
        self.assertIn("isKeyguardShowing=true", script)
        self.assertIn("adb forward tcp:$CAPY_CDP_PORT", script)
        self.assertIn('--port "$CAPY_WEB_PORT" --devtools "http://127.0.0.1:$CAPY_CDP_PORT"', script)
        self.assertIn("adb forward --remove", script)
        self.assertNotIn("KEYCODE", script)


class BuildTest(unittest.TestCase):
    def run_build(self, scratch, commit="c" * 40):
        tree = Path(scratch) / "tree"
        tree.mkdir(exist_ok=True)
        calls = []

        def fake(command, **options):
            calls.append(command)
            site = Path(command[2])
            (site / "pkg").mkdir(parents=True, exist_ok=True)
            (site / bench_web.WASM).write_bytes(b"wasm" + commit.encode())
            return types.SimpleNamespace(returncode=0)

        with patch.object(bench_web.bench_builds, "resolve", return_value={"label": "gabc", "commit": commit}), \
                patch.object(bench_web.bench_builds, "source_tree", return_value=tree):
            return bench_web.build({"ref": "x", "label": None}, "dev-perf", Path(scratch) / "web", fake), calls

    def test_a_built_site_is_reused_for_the_same_commit(self):
        with tempfile.TemporaryDirectory() as scratch:
            first, calls = self.run_build(scratch)
            again, more = self.run_build(scratch)
            self.assertEqual((len(calls), len(more)), (1, 0))
            self.assertEqual(first, again)
            self.assertEqual([calls[0][0], calls[0][1], calls[0][3]], ["bash", "apps/layer-web-gpu/build.sh", "dev-perf"])

    def test_another_commit_rebuilds(self):
        with tempfile.TemporaryDirectory() as scratch:
            self.run_build(scratch)
            _, calls = self.run_build(scratch, commit="d" * 40)
            self.assertEqual(len(calls), 1)


if __name__ == "__main__":
    unittest.main()

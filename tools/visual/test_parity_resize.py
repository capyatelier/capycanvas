import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image
import parity
import parity_resize as resize


class WindowSizes(unittest.TestCase):
    def test_live_crosses_breakpoint_both_ways_and_owner_size_is_logical(self):
        for scale, peak in [(1, [2560, 1440]), (2, [1920, 1080])]:
            (live,) = resize.plans(scale, "live")
            self.assertNotIn(live["initial"], [step["size"] for step in live["steps"]])
            for initial, maximum, monitor in zip(live["initial"], peak, live["monitor"]):
                self.assertLess(maximum, initial)
                self.assertLess(initial, monitor)
            steps = [(s["name"].split("-")[0], s["size"]) for s in live["steps"]]
            self.assertIn(("up", peak), steps)
            for width in (1599, 1600):
                self.assertIn(("up", [width, 900]), steps)
                self.assertIn(("down", [width, 900]), steps)
            self.assertEqual(steps[0][1], steps[-1][1])
            self.assertGreater(live["monitor"][0], peak[0])
        cold = list(resize.plans(2, "cold"))[-1]
        self.assertEqual([v * 2 for v in cold["monitor"]], [3840, 2160])
        (single,) = resize.plans(1, "cold", [1200, 900])
        self.assertEqual(single["steps"], [{"name": "cold-1200x900", "size": [1200, 900]}])
        self.assertNotIn("window-sizes", parity.FULL_STATES)

    def test_private_compositor_auto_maximize_stays_off_where_the_fixture_sizes_the_window(self):
        with tempfile.TemporaryDirectory() as d:
            base = Path(d)
            cases = [
                (host, mode, plan, disabled)
                for host in ("gtk", "gpu")
                for mode, plan, disabled in (
                    ("cold", next(resize.plans(2, "cold")), False),
                    ("live", next(resize.plans(2, "live")), True),
                    ("states", None, host == "gpu"),
                )
            ]
            for host, mode, plan, disabled in cases:
                env = {}
                with patch.object(parity, "build_isolated_env", return_value=env), patch.object(
                    parity, "_short_capture_tmp", return_value=None
                ), patch.object(parity, "cleanup_private_brokers"), patch.object(
                    parity.subprocess, "run"
                ) as run:
                    run.return_value.returncode = 0
                    parity._capture_arm(
                        host,
                        "light",
                        *(plan["initial"] if plan else (1440, 900)),
                        2,
                        [],
                        None,
                        base,
                        base / host / mode,
                        base,
                        base,
                        None,
                        False,
                        1000,
                        "test",
                        True,
                        window_plan=plan
                    )
                self.assertEqual(env.get("LAYER_MOTION_AUTO_MAXIMIZE"), "0" if disabled else None, (host, mode))
                if plan:
                    self.assertEqual(
                        env["LAYER_MOTION_VIEWPORT"], "x".join(str(v * 2) for v in plan["monitor"])
                    )

    def test_comparison_requires_native_input_order_actual_window_frame_and_round_trip(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            plan = {
                "name": "live",
                "monitor": [24, 16],
                "steps": [
                    {"name": "start-10x10", "size": [10, 10]},
                    {"name": "up-15x12", "size": [15, 12]},
                    {"name": "down-10x10", "size": [10, 10]},
                ],
            }
            manifest = {
                "run_id": "r",
                "hosts": ["gtk", "gpu"],
                "themes": ["light"],
                "workspaces": ["paint"],
                "scales": [1],
                "mode": "live",
            }
            for host in manifest["hosts"]:
                dest = resize.cell_dir(root, host, "light", "paint", 1, plan)
                dest.mkdir(parents=True)
                samples = []
                for s in plan["steps"]:
                    w, h = s["size"]
                    Image.new("RGB", (24, 16)).save(dest / (s["name"] + ".png"))
                    (dest / (s["name"] + ".json")).write_text(json.dumps({"dimensions": [24, 16]}))
                    geometry = {
                        "viewport": [w, h],
                        "scale": 1,
                        "workspace_id": "builtin:workspace:illustrator",
                        "work_area": [2, 2, w - 2, h - 2],
                        "panels": {"Layers": [0, 1, 2, h - 1]},
                        "rails": {},
                        "tabs": {"Layers": [0, 1, 2, 1]},
                    }
                    samples.append({"step": s, "origin": [2, 1], "observed": geometry})
                receipt = {
                    "run_id": "r",
                    "pid": 81,
                    "host": host,
                    "theme": "light",
                    "workspace": "paint",
                    "complete": True,
                    "samples": samples,
                }
                (dest / "resize.json").write_text(json.dumps(receipt))
            with patch.object(resize, "plans", return_value=[plan]):

                def report():
                    return resize.compare(root, manifest, parity.WORKSPACE_IDS)

                self.assertEqual(report()["status"], "pass")
                samples[-1]["observed"]["rails"]["Layers"] = [0, 1, 1, 1]

                def save():
                    (dest / "resize.json").write_text(json.dumps(receipt))

                save()
                bad = report()
                self.assertEqual(bad["status"], "fail")
                self.assertEqual(
                    {e["comparison"] for e in bad["differences"]}, {"gtk/gpu", "start-10x10/down-10x10"}
                )
                samples[1]["observed"]["viewport"] = [14, 12]
                save()
                self.assertEqual(report()["status"], "incomplete")
                samples[1]["observed"]["viewport"] = [15, 12]
                samples[1], samples[-1] = samples[-1], samples[1]
                save()
                self.assertTrue(report()["incomplete"])
                samples[1], samples[-1] = samples[-1], samples[1]
                receipt["complete"] = False
                save()
                self.assertTrue(report()["incomplete"])

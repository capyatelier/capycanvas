import json
from pathlib import Path
import tempfile
import unittest

from PIL import Image, ImageDraw

from parity import verdict_exit
from parity_verdict import judge_pair, read_allowlist, verdict


class ElementVerdictTests(unittest.TestCase):
    def setUp(self):
        self.bounds = [12, 8, 66, 22]
        self.capture = {"logical_size": [96, 48], "a11y": {"nodes": [
            {"path": [0, 0], "role": "push button", "name": "Ink", "actions": ["click"],
             "states": ["visible", "showing"], "window_bounds": self.bounds}]}}
        self.image = Image.new("RGB", (96, 48), (238, 238, 238))
        ImageDraw.Draw(self.image).rectangle((28, 16, 51, 19), fill=(70, 70, 70))

    def compare(self, other, capture=None, rules=None, folder=None):
        return judge_pair(self.capture, self.capture if capture is None else capture, self.image, other,
                          workspace="paint", theme="light", state="paint-default", scale=1,
                          calibration={}, exceptions=rules or {}, sheets_dir=folder)

    def test_raw_accessible_offsets_remain_gated_when_painted_buttons_align(self):
        self.capture["inventory"] = {"native_widgets": [
            {"kind": "GtkButton", "tooltip": "Ink", "rect": self.bounds, "path": [0]}]}
        pristine = self.compare(self.image)["elements"][0]
        self.assertEqual(pristine["status"], "pass")
        raw = [self.bounds[0] - 6, self.bounds[1] - 4, *self.bounds[2:]]
        shifted = dict(self.capture, a11y={"nodes": [
            dict(self.capture["a11y"]["nodes"][0], window_bounds=raw)]})
        cell = self.compare(self.image, shifted)
        element, = cell["elements"]
        self.assertEqual((element["gtk_bounds"], element["gpu_bounds"]), (self.bounds, self.bounds))
        self.assertEqual(element["bounds_sources"], ["a11y+native", "a11y+native"])
        self.assertEqual(element["metrics"]["bounds_px"]["value"], 0)
        metric = element["metrics"]["accessible_bounds_px"]
        self.assertEqual(metric["bounds"], [self.bounds, raw])
        self.assertEqual((metric["value"], metric["passed"]), (6, False))
        self.assertEqual(verdict([cell], True, 1)["status"], "fail")

    def test_complete_acquisition_exits_nonzero_on_control_interior(self):
        clean = self.compare(self.image)
        card = lambda cells: {"acquisition": {"complete": True, "expected_hosts": ["gtk", "gpu"]},
                              "verdict": verdict(cells, True, 1)}
        self.assertEqual(verdict_exit(card([clean])), 0)
        other = self.image.copy()
        ImageDraw.Draw(other).rectangle((28, 10, 51, 25), fill=(70, 70, 70))
        with tempfile.TemporaryDirectory() as temp:
            bad = self.compare(other, folder=Path(temp) / "elements")
            report = card([bad])
            self.assertEqual(verdict_exit(report), 1)
            self.assertEqual(report["verdict"]["failed_elements"], 1)
            interior = next(r for r in report["verdict"]["differences"] if r["metric"] == "interior_fraction")
            self.assertGreater(interior["value"], interior["limit"])
            self.assertTrue((Path(temp) / interior["sheet"]).is_file())
        self.assertEqual(verdict_exit(card([])), 2)
        self.assertEqual(verdict([{"workspace":"paint","theme":"light","state":"paint-default","elements":[]}], True, 1)["status"], "incomplete")

    def test_unmatched_and_missing_evidence_prevent_a_clean_verdict(self):
        unmatched = self.compare(self.image, {"a11y": {"nodes": []}})
        result = verdict([unmatched], True, 1)
        self.assertEqual((result["status"], result["differences"][0]["value"]), ("fail", "GTK only"))
        clean = self.compare(self.image)
        self.assertEqual(verdict([clean], True, 1, ["font reference missing"])["status"], "incomplete")

    def test_exception_is_bounded_reviewed_and_local_to_one_measurement(self):
        other = self.image.copy()
        for x in range(13, 77, 3):
            for y in range(9, 29, 4):
                other.putpixel((x, y), (180, 180, 180))
        original = self.compare(other)["elements"][0]
        rule = {"workspace": "paint", "theme": "light", "state": "paint-default", "element": original["id"],
                "metric": "interior_fraction", "maximum": 0.25, "reviewer": "Root",
                "reason": "test raster fixture", "evidence": "synthetic fixture"}
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "allowlist.json"
            local = dict(rule, metric="local_fraction", maximum=0.4)
            path.write_text(json.dumps([rule]))
            self.assertEqual(self.compare(other, rules=read_allowlist(path))["elements"][0]["status"], "fail")
            path.write_text(json.dumps([rule, local]))
            allowed = self.compare(other, rules=read_allowlist(path))["elements"][0]
            self.assertEqual(allowed["status"], "accepted")
            self.assertEqual(allowed["metrics"]["interior_fraction"]["exception"], rule)
            for change in ({"maximum": 0.025}, {"element": "different"}, {"theme": "dark"}):
                path.write_text(json.dumps([dict(rule, **change), local]))
                self.assertEqual(self.compare(other, rules=read_allowlist(path))["elements"][0]["status"], "fail")
            for change in ({"reviewer": ""}, {"element": "*"}, {"metric": "bounds_px"}, {"evidence": ""}):
                path.write_text(json.dumps([dict(rule, **change)]))
                with self.assertRaises(ValueError):
                    read_allowlist(path)

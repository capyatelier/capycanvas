import hashlib
import json
import unittest

from PIL import Image

from check_parity_oracle import FIXTURES, check_report, detected_landmark, glyph_spacing, missing_features, witness_cases
from parity import verdict_exit
from parity_verdict import judge_pair, verdict


CASES = {case["feature"]: case for case in witness_cases()}


def sample_images(case):
    _, _, width, height = case["source_rect"]
    x, y, w, h = case.get("sheet_crop", [0, 0, width, height])
    with Image.open(case["sheet"]) as sheet:
        return {host: sheet.crop((offset + x, y, offset + x + w, y + h)).convert("RGB")
                for host, offset in (("gtk", 0), ("gpu", width))}


def compare(case, images, left="gtk", right="gpu"):
    cell = judge_pair(case["capture"][left], case["capture"][right], images[left], images[right],
                      workspace=case["workspace"], theme=case["theme"], state=case["state"],
                      scale=case["scale"], calibration=None, exceptions={})
    return cell, verdict([cell], acquisition_complete=True, expected_pairs=1)


class CapturedOwnerExamples(unittest.TestCase):
    def test_one_native_pair_per_witness_matches_its_source_hashes(self):
        originals = json.loads((FIXTURES / "source-frames.json").read_text())
        seen = set()
        witnesses = {case["oracle_item"]: case for case in CASES.values()}
        self.assertEqual(set(witnesses), set(range(1, 19)))
        self.assertEqual({c["sheet"] for c in witnesses.values()}, set(FIXTURES.glob("*.webp")))
        for item, case in witnesses.items():
            _, _, width, height = case["source_rect"]
            with self.subTest(item=item), Image.open(case["sheet"]) as sheet:
                self.assertEqual(sheet.size, (2 * width, height))
                for host, x in (("gtk", 0), ("gpu", width)):
                    receipt = case["sources"][host]
                    seen.add(receipt["frame"])
                    source = originals[receipt["frame"]]
                    self.assertRegex(source["sha256"], r"^[0-9a-f]{64}$")
                    self.assertGreater(source["captured_unix_ms"], 0)
                    pixels = sheet.crop((x, 0, x + width, height)).convert("RGB").tobytes()
                    self.assertEqual(hashlib.sha256(pixels).hexdigest(), receipt["rgb_sha256"])
        self.assertEqual(seen, set(originals))

    def test_native_features_fail_the_cli_verdict_and_each_unchanged_half_passes(self):
        for feature, case in CASES.items():
            with self.subTest(feature=feature):
                images = sample_images(case)
                cell, result = compare(case, images)
                self.assertEqual(verdict_exit({"verdict": result}), 1)
                self.assertEqual(missing_features(case, cell, images), [])
                ranked = {(r["element"], r["metric"]) for r in result["differences"] if not r["accepted"]}
                for element, checks in case["expected"].items():
                    self.assertTrue({(element, k) for k in checks} <= ranked, element)
                for host in ("gtk", "gpu"):
                    _, same = compare(case, images, host, host)
                    self.assertEqual(verdict_exit({"verdict": same}), 0, same["differences"])

    def test_camera_gap_and_width_follow_glyphs_and_fail_independently(self):
        case = CASES["paint-camera-text"]
        images = sample_images(case)
        cell, _ = compare(case, images)
        spec = case["glyph_spacing"]
        row = next(e for e in cell["elements"] if e["id"] == spec["element"])
        bounds = row["gtk_bounds"]
        for dx in (0, 4):
            measured = glyph_spacing(images["gtk"], [bounds[0] + dx, *bounds[1:]], 1, spec)
            self.assertEqual((measured["gap"], measured["width"]), (2, 56))
        bounds = row["gpu_bounds"]
        native = images["gpu"]
        baseline = glyph_spacing(native, bounds, 1, spec)
        self.assertEqual((baseline["gap"], baseline["width"]), (4, 59))
        top = bounds[1] + baseline["glyph_region"][1]
        bottom = top + spec["band_height"]
        for glyph, shift, expected in ((2, 2, (2, 59)), (-1, 1, (4, 58))):
            with self.subTest(shifted_glyph=glyph):
                start, end = (int(bounds[0] + x) for x in baseline["bands"][glyph])
                edited = native.copy()
                edited.paste(native.crop((start, top, end + shift, bottom)), (start - shift, top))
                measured = glyph_spacing(edited, bounds, 1, spec)
                self.assertEqual((measured["gap"], measured["width"]), expected)
                failures = missing_features(case, cell, dict(images, gpu=edited))
                self.assertTrue(any(spec["name"] in failure and "expected" in failure for failure in failures))

    def test_sketch_well_surrounds_aligned_selected_pill_and_the_same_sheet_contains_the_ellipsis(self):
        case = CASES["sketch-switcher"]
        self.assertEqual(case["sheet"], CASES["sketch-options-ink"]["sheet"])
        for host, image in sample_images(case).items():
            x, y = case["source_rect"][:2]
            blue = [row + y for row in range(image.height)
                    if image.getpixel((650 - x, row))[2] - image.getpixel((650 - x, row))[0] > 25]
            self.assertEqual((min(blue), max(blue)), (19, 44))
            background = image.getpixel((690 - x, 0))
            well = [row + y for row in range(image.height) if image.getpixel((690 - x, row)) != background]
            self.assertEqual((min(well), max(well)), (14, 49) if host == "gtk" else (8, 55))

    def test_unrelated_colour_differences_and_wrong_theme_workspace_or_scale_cannot_qualify(self):
        case = CASES["paint-color"]
        cell, _ = compare(case, sample_images(case))
        panel = next(e for e in cell["elements"] if e["id"] == "color/panel/color")
        self.assertFalse(detected_landmark(panel["metrics"]["local_fraction"], [185, 255, 8, 8]))
        light = dict(cell, state="paint-default")
        report = {"acquisition": {"complete": True}, "verdict": {"status": "fail"}, "elements": [light]}
        ok, messages = check_report(report, [case, CASES["paint-dark-opacity"]])
        self.assertFalse(ok)
        self.assertTrue(any(m.startswith("DETECTED #2 paint-color light ") for m in messages))
        self.assertTrue(any(m.startswith("MISSING #2 paint-color dark:") for m in messages))
        self.assertFalse(any("#18 paint-dark-opacity light" in m for m in messages))
        for different in (dict(light, workspace="sketch"), dict(light, scale=2)):
            _, messages = check_report(dict(report, elements=[different]), [case])
            self.assertFalse(any(m.startswith("DETECTED") for m in messages))

import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from parity_verdict import judge_pair
from parity_metrics import FONT_SPEC, FONT_SPEC_SHA, RasterMetrics, calibrate_font, font_style_key, load_font_calibration, region_evidence, srgb_lab


FONT_SAMPLE = "Hgjpq 012 AM"


def glyphs(text, position=(8, 24), size=(192, 32)):
    im = Image.new("L", size, 255)
    ImageDraw.Draw(im).text(position, text, fill=0, font=ImageFont.load_default(size=14), anchor="ls")
    return im.convert("RGB")


def edge_tone(image):
    alpha = 1 - np.asarray(image, dtype=float) / 255
    delta = np.where((alpha > 0.18) & (alpha < 0.36), 0.10, 0.)
    return Image.fromarray(np.rint((1 - alpha - delta) * 255).astype("uint8"))


class RasterTest(unittest.TestCase):
    def test_d65_lab_reference_primaries_and_white(self):
        np.testing.assert_allclose(srgb_lab([[255, 0, 0], [0, 255, 0], [0, 0, 255], [255]*3]),
            [[53.241, 80.092, 67.203], [87.735, -86.183, 83.179],
             [32.297, 79.188, -107.86], [100, 0, 0]], atol=0.01)

    def test_origin_aligned_bounds_and_missing_visible_area(self):
        a = Image.new("RGB", (40, 40), "white")
        b = a.copy()
        ImageDraw.Draw(a).rectangle((4, 6, 15, 13), fill="black")
        ImageDraw.Draw(b).rectangle((8, 10, 19, 17), fill="black")
        raster = RasterMetrics(a, b, 2)
        bounds = ([2, 3, 6, 4], [4, 5, 6, 4])
        result = raster.measure(*bounds)
        self.assertEqual(result["bounds_px"]["value"], 2)
        self.assertEqual(result["interior_fraction"]["value"], 0)
        wide = raster.measure(bounds[0], [4, 5, 7, 4])
        self.assertAlmostEqual(wide["interior_fraction"]["value"], 2/14)
        self.assertEqual(raster.crops(bounds[0], [4, 5, 7, 4])[2].getpixel((13, 7)), (255, 0, 255))
        self.assertFalse(raster.measure([-2, 1, 5, 2], [1, 1, 5, 2])["interior_fraction"]["passed"])

    def test_fractional_adjacent_edges_share_the_same_device_pixel_boundary(self):
        gtk = Image.new("RGB", (8, 4), "white")
        gpu = gtk.copy()
        ImageDraw.Draw(gpu).line((2, 0, 2, 3), fill="black")
        raster = RasterMetrics(gtk, gpu)
        first, second = [0.4, 0, 2.4, 4], [2.8, 0, 2.4, 4]
        metric = raster.measure(first, first)["local_fraction"]
        self.assertEqual(region_evidence(metric, first)["pixels"], 4)
        self.assertEqual(raster.crops(first, first)[0].width, 3)
        self.assertEqual(raster.measure(second, second)["interior_fraction"]["value"], 0)

    def test_three_pixel_internal_slider_change_fails_inside_identical_bounds(self):
        a = Image.new("RGB", (100, 12), "white")
        b = a.copy()
        ImageDraw.Draw(a).rectangle((8, 5, 90, 7), fill="#606060")
        ImageDraw.Draw(b).rectangle((8, 5, 40, 7), fill="#606060")
        result = RasterMetrics(a, b).measure([0, 0, 100, 12], [0, 0, 100, 12])
        self.assertTrue(result["bounds_px"]["passed"])
        self.assertFalse(result["interior_fraction"]["passed"])

    def test_small_missing_grip_and_single_pixel_scrollbar_survive_panel_averaging(self):
        original = Image.new("RGB", (380, 280), "#bbbbbb")
        candidate = original.copy()
        draw = ImageDraw.Draw(candidate)
        draw.line((361, 15, 361, 251), fill="#999999")
        draw.rectangle((11, 19, 12, 20), fill="#666666")
        bounds = [4, 5, 370, 250]
        result = RasterMetrics(original, candidate).measure(bounds, bounds)
        self.assertTrue(result["interior_fraction"]["passed"])
        metric = result["local_fraction"]
        self.assertFalse(metric["passed"])
        self.assertNotIn("raw_mask", metric)
        for box, expected in [([0,0,20,20], [7,14,2,2]), ([350,5,15,245], [357,10,1,237])]:
            found = region_evidence(metric, box)
            self.assertEqual(found["bounds"], expected)
            self.assertEqual(found["pixels"], expected[2] * expected[3])
        exact = RasterMetrics(original, original).measure(bounds, bounds)["local_fraction"]
        self.assertIsNone(exact["mask"])
        self.assertIsNone(region_evidence(exact, bounds)["bounds"])

    def test_flat_role_drift_detected_below_pixel_delta_threshold(self):
        result = RasterMetrics(Image.new("RGB", (12, 12), "#808080"), Image.new("RGB", (12, 12), "#878787")).measure([0,0,12,12], [0,0,12,12])
        self.assertFalse(result["flat_delta_e"]["passed"])
        self.assertEqual(result["interior_fraction"]["value"], 0)

    def test_calibrated_aa_keeps_glyph_motion_colour_and_shape_failures(self):
        ref = glyphs(FONT_SAMPLE)
        bounds = [0, 0, 192, 32]
        control = calibrate_font(ref, edge_tone(ref), bounds, bounds, text=FONT_SAMPLE)
        origin = glyphs("Opacity 100%")
        actual = edge_tone(origin)
        black = np.asarray(origin)[:, :, 0] < 253
        y, x = np.nonzero(black)
        box = [int(x.min())-1, int(y.min())-1, int(np.ptp(x))+3, int(np.ptp(y))+3]
        def measure(image, **kwargs):
            return RasterMetrics(origin, image).measure(box, box, text=True, calibration=control, **kwargs)
        m = measure(actual)
        self.assertGreater(m["interior_fraction"]["aa_pixels"], 0)
        self.assertLess(m["interior_fraction"]["value"], m["interior_fraction"]["raw_fraction"])
        rect = [0, 0, box[2], box[3]]
        raw = region_evidence(m["local_fraction"], rect, raw=True)
        aa = region_evidence(m["local_fraction"], rect)
        self.assertEqual(raw["pixels"] - aa["pixels"], m["interior_fraction"]["aa_pixels"])
        for other in (glyphs("Opacity 100%", (10, 24)), glyphs("Opacity 100%", (8, 26)), glyphs("Opacity 150%")):
            self.assertFalse(measure(other)["interior_fraction"]["passed"])
        self.assertFalse(measure(glyphs("Opacity 100%", (8, 26)))["baseline_px"]["passed"])
        self.assertFalse(measure(actual, gtk_baseline=24, gpu_baseline=26)["baseline_px"]["passed"])
        colored = np.asarray(origin).copy()
        gray = colored[:, :, 0].copy()
        fringes = (gray > 165) & (gray < 205)
        colored[fringes, 0] += 25
        corrected = measure(Image.fromarray(colored))
        self.assertEqual(corrected["interior_fraction"]["aa_pixels"], 0)
        self.assertGreater(corrected["interior_fraction"]["raw_fraction"], 0)
        blank = measure(Image.new("RGB", origin.size, "white"))
        self.assertFalse(blank["text_ink_missing"]["passed"])

    def test_verified_child_edges_in_parent_use_exact_pixel_pairs_and_face(self):
        bounds = [0, 0, 192, 32]
        sample = glyphs(FONT_SAMPLE)
        control = calibrate_font(sample, edge_tone(sample), bounds, bounds, text=FONT_SAMPLE)
        label = "Opacity 100%"
        face = "a" * 64
        font = dict(control, size_units=15019, status="measured", weight=500, family="Adwaita Sans", gpu_requested_family="sans-serif",
                    verified_chars=label, font_sha256=face)
        gtk_image = glyphs(label)
        gpu_image = edge_tone(gtk_image)
        text_bounds = [3, 1, 125, 29]
        style = dict(bounds=text_bounds, text_bounds=text_bounds, text=label, font_weight=500)
        gtk = dict(style, font_size=15019/1024, font_family="Adwaita Sans", font_sha256=face)
        gpu = dict(style, font_size=44/3, font_family="sans-serif")
        pairs = [
            dict(id="panel", role="panel", gtk=dict(bounds=bounds), gpu=dict(bounds=bounds)),
            dict(id="shifted", role="panel", gtk=dict(bounds=bounds), gpu=dict(bounds=[1, 0, 191, 32])),
            dict(id="label", role="text", gtk=gtk, gpu=gpu),
        ]
        def judge():
            with patch("parity_verdict.match_elements", return_value=pairs):
                return judge_pair({}, {}, gtk_image, gpu_image, workspace="paint", state="default",
                                  theme="light", scale=1, calibration={font_style_key(15019,500): font}, exceptions={})["elements"]
        parent, shifted, child = judge()
        self.assertEqual(child["font_control_weight"], 500)
        self.assertEqual(child["text"], [label, label])
        count = child["metrics"]["interior_fraction"]["aa_pixels"]
        self.assertGreater(count, 0)
        self.assertEqual(parent["metrics"]["interior_fraction"]["aa_pixels"], count)
        self.assertTrue(parent["metrics"]["local_fraction"]["passed"])
        self.assertGreater(region_evidence(parent["metrics"]["local_fraction"], bounds, raw=True)["pixels"], 0)
        self.assertEqual(shifted["metrics"]["interior_fraction"]["aa_pixels"], 0)
        self.assertFalse(shifted["metrics"]["local_fraction"]["passed"])
        for source, key, wrong in ((gtk, "font_sha256", "b" * 64), (gpu, "font_family", "serif"),
                                   (gpu, "font_size", 15018/1024), (gpu, "font_weight", 400), (gpu, "font_sha256", "b"*64),
                                   (font, "status", "unsupported"), (font, "verified_chars", "Opacity")):
            with patch.dict(source, {key: wrong}):
                parent, _, child = judge()
                self.assertIsNone(child["font_control_weight"])
                self.assertTrue(child["font_control_reason"])
                self.assertFalse(parent["metrics"]["local_fraction"]["passed"])
                self.assertEqual(parent["metrics"]["interior_fraction"]["aa_pixels"], 0)

    def test_fixed_glyphs_native_styles_fallback_and_rendered_shape(self):
        spec = FONT_SPEC
        cell_w, cell_h = spec["cell"]
        columns = spec["columns"]
        lines = (len(spec["glyphs"]) + columns-1) // columns
        size = (cell_w * columns, cell_h * lines * len(spec["styles"]))
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / host for host in ("gtk", "gpu")]
            for path in paths:
                path.mkdir()
                image = Image.new("RGB", size, "white")
                draw = ImageDraw.Draw(image)
                samples = []
                for row, (units, weight) in enumerate(spec["styles"]):
                    font = ImageFont.load_default(size=round(units / 1024))
                    for i, glyph in enumerate(spec["glyphs"]):
                        x = (i % columns) * cell_w + spec["origin"][0]
                        y = (row * lines + i // columns) * cell_h + spec["origin"][1]
                        if path.name == "gpu" and glyph == "H":
                            x += 4
                        draw.text((x, y), glyph, anchor="ls", font=font, fill="black")
                    chars = spec["glyphs"].replace("×", "") if path.name == "gpu" else spec["glyphs"]
                    samples.append(dict(size_units=units, weight=weight, family=spec["family"],
                                        requested_family=spec["family"] if path.name=="gtk" else "sans-serif",
                                        verified_chars=chars, font_sha256="a"*64, resolved_style=True))
                png = path / "font-calibration.png"
                image.save(png)
                meta = dict(schema=2, spec_sha256=FONT_SPEC_SHA, run_id="r1", host=path.name, theme="light",
                            scale=1, size=size, foreground=[0]*3, background=[255]*3, samples=samples,
                            png_sha256=hashlib.sha256(png.read_bytes()).hexdigest())
                sidecar = path / "font-calibration.json"
                sidecar.write_text(json.dumps(meta))
            def read():
                return load_font_calibration(*paths, run_id="r1", theme="light", scale=1)
            controls = read()
            self.assertEqual(set(controls), {font_style_key(*s) for s in spec["styles"]})
            medium = controls[font_style_key(15019, 500)]
            self.assertEqual(medium["status"], "measured")
            self.assertIn("·", medium["verified_chars"])
            self.assertIn("missing glyph", medium["excluded_glyphs"]["×"])
            self.assertIn("shape differs", medium["excluded_glyphs"]["H"])
            for field, value in (("run_id", "old"), ("png_sha256", "0"*64), ("spec_sha256", "0"*64), ("scale", 2)):
                sidecar.write_text(json.dumps({**meta, field: value}))
                with self.assertRaises(ValueError):
                    read()
            meta["samples"][0]["font_sha256"] = "b"*64
            meta["samples"][1]["resolved_style"] = False
            meta["samples"][2]["family"] = "Cantarell"
            meta["samples"][3]["font_sha256"] = None
            sidecar.write_text(json.dumps(meta))
            changed = read()
            self.assertEqual(changed[font_style_key(15019, 400)]["status"], "unsupported")
            self.assertEqual(changed[font_style_key(15019, 500)]["status"], "unsupported")
            self.assertIn("Cantarell", changed[font_style_key(15019, 600)]["reason"])
            self.assertEqual(changed[font_style_key(15019, 700)]["status"], "unsupported")
            self.assertEqual(changed[font_style_key(13517, 400)]["status"], "measured")
            self.assertIsNone(font_style_key(15019, 500.0001))

    def test_fixed_reference_keeps_different_ui_advances_visible(self):
        bounds = [0,0,192,32]
        sample = glyphs(FONT_SAMPLE)
        calibration = calibrate_font(sample, edge_tone(sample), bounds, bounds, text=FONT_SAMPLE)
        def label(inner):
            im = Image.new("RGB",(192,32),"white")
            draw = ImageDraw.Draw(im)
            font = ImageFont.load_default(size=14)
            for x, char in ((8,"H"),(inner,"1"),(50,"g")):
                draw.text((x,24), char, font=font, fill="black", anchor="ls")
            return im
        metrics = RasterMetrics(label(30),label(32)).measure(bounds,bounds,text=True,calibration=calibration)
        self.assertTrue(metrics["extent_px"]["passed"])
        self.assertFalse(metrics["local_fraction"]["passed"])


if __name__ == "__main__":
    unittest.main()

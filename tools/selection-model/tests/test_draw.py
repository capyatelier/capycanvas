import json
import stat
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np

HERE = Path(__file__).parents[1]
sys.path.insert(0, str(HERE))
from draw import ACROSS, SIZE, THREE, compose, compose_picture, paint, plan
from examples import FINDING_ODDS, Library, outlined_picture
from labels import side_by_side


def fake_sheet(scene_path, out_dir):
    scene = json.loads(scene_path.read_text())
    width, height = scene["canvas"]["width_px"], scene["canvas"]["height_px"]
    canvas = np.full((height, width, 3), 255, np.uint8)
    for stroke in scene["strokes"]:
        points = np.array([[sample[1], sample[2]] for sample in stroke["samples"]], np.float32)
        if len(points) < 2:
            continue
        rgb = np.clip(np.array(stroke["color_linear"], np.float32) ** (1 / 2.2), 0, 1)
        bgr = tuple(int(round(channel * 255)) for channel in rgb[::-1])
        width_px = max(2, int(round(stroke["brush"]["diameter_px"])))
        cv2.polylines(canvas, [np.round(points).astype(np.int32)], False, bgr, width_px, cv2.LINE_AA)
    cv2.imwrite(str(out_dir / f"{scene_path.stem}_t0.png"), canvas)


def make_source_picture(folder, name, rng):
    image = np.full((600, 600, 3), 230, np.uint8)
    mask = np.zeros((600, 600), bool)
    cv2.circle(mask_u8 := np.zeros((600, 600), np.uint8), (300, 300), 210, 255, -1)
    mask = mask_u8 > 127
    image[mask] = (40, 120, 210)
    image[mask & (np.arange(600)[:, None] < 300)] = (210, 80, 60)
    image[mask & (np.arange(600)[None, :] > 320)] = (70, 190, 90)
    image = np.clip(image.astype(np.int16) + rng.integers(-8, 9, image.shape), 0, 255).astype(np.uint8)
    cv2.imwrite(str(folder / f"{name}.png"), image)
    x, y, right, bottom = 70, 70, 530, 530
    crop = mask[y:bottom, x:right]
    cv2.imwrite(str(folder / "labels" / f"{name}-0.png"), side_by_side(crop, np.ones_like(crop)))
    return dict(file=f"{name}.png", look="photo", outlines=[dict(name=f"{name}-0", frame=[x, y, right, bottom], shows=[], whole=None, beside=[])])


class Drawings(unittest.TestCase):
    def two_figure_setup(self):
        first = np.zeros((SIZE, SIZE), np.uint8)
        first[200:700, 200:450] = 1
        first[200:700, 450:700] = 2

        second = np.zeros((SIZE, SIZE), np.uint8)
        second[450:950, 550:800] = 1
        second[450:950, 800:1050] = 2
        second[first > 0] = 0

        ink_tile = np.ones((SIZE, SIZE, 3), np.float32)
        for full in (first, second):
            edges = cv2.morphologyEx(full, cv2.MORPH_GRADIENT, THREE) > 0
            ink_tile[cv2.dilate(edges.astype(np.uint8), np.ones((7, 7), np.uint8)) > 0] = 0.0

        row = dict(
            i=0,
            kind="filled",
            ground="paper",
            base=[0.96, 0.96, 0.96],
            width=8.0,
            ink=[0.05, 0.05, 0.05],
            figures=[
                dict(name="first", fills={"1": [0.8, 0.2, 0.2], "2": [0.2, 0.6, 0.8]}, body=None),
                dict(name="second", fills={"1": [0.3, 0.7, 0.3], "2": [0.8, 0.7, 0.2]}, body=None),
            ],
        )
        return row, [(first, []), (second, [])], ink_tile

    def test_areas_and_whole_figures_do_not_overlap_outside_the_figure(self):
        row, kept, ink_tile = self.two_figure_setup()
        _, goals, _ = compose_picture("0", row, kept, ink_tile, None, None)

        wholes = {label: target for label, whole, target, _ in goals if whole is None}
        areas = [(label, whole, target) for label, whole, target, _ in goals if whole is not None]
        self.assertEqual(len(wholes), 2)
        self.assertGreaterEqual(len(areas), 4)

        names = list(wholes)
        self.assertFalse((wholes[names[0]] & wholes[names[1]]).any())

        by_figure = {name: [] for name in names}
        for _, whole, target in areas:
            self.assertFalse((target & ~wholes[whole]).any())
            for other in names:
                if other != whole:
                    self.assertFalse((target & wholes[other]).any())
            for sibling in by_figure[whole]:
                self.assertFalse((target & sibling).any())
            by_figure[whole].append(target)

    def test_ink_line_is_untrusted_for_an_area(self):
        row, kept, ink_tile = self.two_figure_setup()
        ink = 1 - ink_tile.mean(2)
        band = cv2.dilate((ink > 0.15).astype(np.uint8), THREE) > 0

        _, goals, _ = compose_picture("0", row, kept, ink_tile, None, None)
        areas = [(label, target, trusted) for label, whole, target, trusted in goals if whole is not None]
        self.assertGreaterEqual(len(areas), 4)

        for label, whole, target, trusted in goals:
            if whole is None:
                self.assertTrue(trusted.all(), label)
            else:
                self.assertFalse((target & band).any(), label)
                self.assertFalse(trusted[band].any(), label)
                self.assertTrue(trusted[target].all(), label)

    def test_plan_and_compose_with_fake_painted_sheet(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            pictures, work = root / "pictures", root / "work"
            (pictures / "labels").mkdir(parents=True)
            rng = np.random.default_rng(12)
            sources = [make_source_picture(pictures, f"src-{idx}", rng) for idx in range(2)]
            (pictures / "index.json").write_text(json.dumps(dict(cutouts=[], backdrops=[], products={}, pictures=sources)))

            shard_dir = plan(pictures, work, count=3, shard=0, shards=1, seed=4711)
            self.assertEqual(len(json.loads((shard_dir / "pictures.json").read_text())), 3)
            scenes = sorted(shard_dir.glob("scene-*.json"))
            self.assertTrue(any(scene.name.startswith("scene-ink") for scene in scenes))

            out_dir = shard_dir / "out"
            out_dir.mkdir()
            for scene in scenes:
                fake_sheet(scene, out_dir)

            added = compose(pictures, work)
            self.assertEqual(len(added), 3)

            index = json.loads((pictures / "index.json").read_text())
            drawings = [entry for entry in index["pictures"] if entry["look"] == "drawing"]
            self.assertEqual(len(drawings), 3)
            self.assertEqual(len(index["pictures"]), len(sources) + 3)

            for entry in drawings:
                image = cv2.imread(str(pictures / entry["file"]))
                self.assertEqual(image.shape, (SIZE, SIZE, 3))
                self.assertTrue(entry["outlines"])
                for outline in entry["outlines"]:
                    self.assertTrue((pictures / "labels" / f"{outline['name']}.png").exists())
                    self.assertIn("shows", outline)
                    self.assertIn("beside", outline)

            library = Library(pictures)
            self.assertTrue(library.offers("drawing", "whole"))
            example = outlined_picture(library, "drawing", "whole", 256, FINDING_ODDS, np.random.default_rng(3))
            self.assertIsNotNone(example)

            compose(pictures, work)
            after_repeat = json.loads((pictures / "index.json").read_text())
            self.assertEqual(len(after_repeat["pictures"]), len(index["pictures"]))

    def test_paint_invokes_gpu_bench_and_skips_rendered_scenes(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            shard = root / "work" / "shard-0"
            shard.mkdir(parents=True)
            (shard / "pictures.json").write_text("[]")
            scene = dict(canvas=dict(width_px=SIZE * ACROSS, height_px=SIZE * ACROSS), frames_per_second=8, strokes=[], snapshots_s=[0.5])
            (shard / "scene-ink0.json").write_text(json.dumps(scene))

            log = root / "calls.txt"
            stub = root / "fake-bench.py"
            stub.write_text(
                f"#!{sys.executable}\n"
                "import sys\n"
                "from pathlib import Path\n"
                "assert sys.argv[1] == '--replay'\n"
                "scene, out = Path(sys.argv[2]), Path(sys.argv[3])\n"
                f"with open({str(log)!r}, 'a') as f: f.write(scene.name + '\\n')\n"
                "(out / f'{scene.stem}_t0.png').write_bytes(b'ok')\n"
            )
            stub.chmod(stub.stat().st_mode | stat.S_IXUSR)

            self.assertEqual(paint(root / "work", stub), 1)
            self.assertEqual(paint(root / "work", stub), 0)
            self.assertEqual(log.read_text().splitlines(), ["scene-ink0.json"])


if __name__ == "__main__":
    unittest.main()

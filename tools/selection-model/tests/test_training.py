import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np
import torch
from safetensors.torch import load_file, save_file

HERE = Path(__file__).parents[1]
sys.path.insert(0, str(HERE))
from blend import blended
from examples import Library, make_example
from export import tensors
from model import NOT_A_POINT, SelectionModel
from evaluate import outline_found
from selecting import outline_map
from shrink import narrow, round_weights
from train_outline import distance_inside, outline_example, on_color_step, outline_cost

RECIPE, OUTLINE_RECIPE = (json.loads((HERE / name).read_text()) for name in ("recipe.json", "outline-recipe.json"))


class Training(unittest.TestCase):
    def test_readme_names_only_files_that_exist_or_that_it_makes(self):
        made = {"weights/trained.safetensors", "weights/with-outlines.safetensors", "weights/unmoved.safetensors", "weights/blended.safetensors", "weights/mine.safetensors", "weights/mine-outlines.safetensors", "result.json", "index.json"}
        named = set(re.findall(r"[\w/-]+\.(?:py|json|txt|md|safetensors)", (HERE / "README.md").read_text()))
        self.assertEqual({name for name in named - made if not (HERE / name).exists()}, set())
        self.assertIn(RECIPE["result"], made)

    def test_recipe_starts_from_the_included_weights(self):
        model = SelectionModel()
        model.load(HERE / RECIPE["start"])
        narrow(model, RECIPE["hidden"])
        round_weights(model, RECIPE["bits"])
        with torch.inference_mode():
            guesses, ratings = model.decode(model.image_encoder(torch.zeros(1, 3, 768, 768)), torch.full((1, 2, 2), 300.0), torch.tensor([[1, NOT_A_POINT]]), -torch.ones(1, 1, 192, 192), 768, torch.zeros(1, 2, 192, 192))
        self.assertEqual((guesses.shape, ratings.shape), ((1, 4, 192, 192), (1, 4)))

    def test_padding_of_shorter_prompts_changes_nothing(self):
        model = SelectionModel()
        model.load(HERE / RECIPE["start"])
        points, kinds = torch.full((1, 5, 2), 380.0), torch.tensor([[1, NOT_A_POINT, NOT_A_POINT, NOT_A_POINT, NOT_A_POINT]])
        rest = -torch.ones(1, 1, 192, 192), 768, torch.zeros(1, 2, 192, 192)
        with torch.inference_mode():
            reading = model.image_encoder(torch.zeros(1, 3, 768, 768))
            alone = model.decode(reading, points[:, :2], kinds[:, :2], *rest)
            padded = model.decode(reading, points, kinds, *rest, padding=torch.arange(5)[None] > 1)
        for one, other in zip(alone, padded):
            torch.testing.assert_close(one, other, rtol=0, atol=1e-3)

    def test_shipped_network_finds_the_rim_and_not_the_line_inside_it(self):
        model = SelectionModel().eval()
        model.load(HERE / "weights/selection.safetensors")
        y, x = np.mgrid[:600, :800]
        away = np.hypot(y - 300, x - 400)
        picture = np.where((away < 200)[..., None], (200, 90, 60), (150, 170, 190)).astype(np.uint8)
        picture[np.abs(away - 186) < 3] = 255
        self.assertGreater(outline_found(outline_map(model, picture, RECIPE["size"]), away < 200), 0.95)

    def test_weights_without_the_outline_part_export_none(self):
        with tempfile.TemporaryDirectory() as folder:
            kept = {name: values for name, values in load_file(HERE / "weights/selection.safetensors").items() if "outline_decoder" not in name}
            save_file(kept, f"{folder}/earlier.safetensors")
            model = SelectionModel()
            model.load(f"{folder}/earlier.safetensors")
        with torch.no_grad():
            self.assertEqual([name for name, _ in tensors(model) if "outline_decoder" in name], [])

    def test_blend_mixes_only_the_outline_part(self):
        first, second = ({"selection": torch.tensor([0.1, 3.0]).half(), "outline_decoder.cells": torch.tensor([value]).half()} for value in (1.0, 5.0))
        mixed = blended(first, second, 0.75)
        self.assertTrue(torch.equal(mixed["selection"], first["selection"]))
        self.assertEqual(mixed["outline_decoder.cells"].item(), 4)
        for other in ({"selection": first["selection"]}, second | {"selection": second["selection"] + 1}):
            with self.assertRaises(ValueError):
                blended(first, other, 0.75)

    def test_outline_cost_prefers_the_right_line(self):
        y, x = np.mgrid[:96, :96]
        depth = distance_inside(np.hypot(y - 48, x - 48) < 30)
        self.assertAlmostEqual(float(depth[48, 48]), 30, delta=1)
        away, inside, known = (torch.from_numpy(part)[None] for part in (np.abs(depth), depth > 0, np.ones((96, 96), bool)))
        right, shifted = (torch.where((torch.from_numpy(depth)[None] - offset).abs() < 1, 6.0, -6.0) for offset in (0, 5))
        self.assertLess(outline_cost(right, away, inside, known, torch.ones(1)) * 3, outline_cost(shifted, away, inside, known, torch.ones(1)))

    def test_rough_outline_moves_to_the_color_step(self):
        y, x = np.mgrid[:200, :200]
        away, turn = np.hypot(y - 100, x - 100), np.arctan2(y - 100, x - 100)
        disc, rough = away < 60, away < 62 + np.sin(turn * 9)
        picture = np.where(disc[..., None], (200, 90, 60), (150, 170, 190)).astype(np.uint8)
        moved = on_color_step(rough, picture, OUTLINE_RECIPE["rough_moves"])
        self.assertLess((moved != disc).sum() * 10, (rough != disc).sum())

    def test_own_pictures_from_the_readme(self):
        index = json.loads(re.search(r"```json\n(.*?)```", (HERE / "README.md").read_text(), re.S)[1])
        changes, outline_changes = (json.loads(re.search(rf"{command} '(.*?)'", (HERE / "README.md").read_text(), re.S)[1]) for command in ("train.py recipe.json", r"continue.*?train_outline.py outline-recipe.json"))
        with tempfile.TemporaryDirectory() as folder:
            y, x = np.mgrid[:600, :800]
            knight, helmet = np.hypot(y - 320, (x - 400) * 1.6) < 250, np.hypot(y - 140, x - 400) < 60
            cv2.imwrite(f"{folder}/knight.jpg", np.where((knight | helmet)[..., None], (60, 90, 200), (160, 150, 90)).astype(np.uint8))
            cv2.imwrite(f"{folder}/knight-outline.png", (knight | helmet) * np.uint8(255))
            cv2.imwrite(f"{folder}/knight-helmet.png", helmet * np.uint8(255))
            Path(folder, "index.json").write_text(json.dumps(index))
            library, rng = Library(folder, changes["mix"]), np.random.default_rng(1)
            image, target, trusted, earlier = make_example(library, RECIPE["size"], rng)
            outline_recipe = OUTLINE_RECIPE | outline_changes
            picture, *_ = outline_example(Library(folder, outline_recipe["mix"]), outline_recipe["size"], outline_recipe["rough_moves"], rng)
        self.assertEqual(outline_changes["start"], changes["result"])
        self.assertEqual(picture.shape, image.shape)
        self.assertEqual(image.shape, (RECIPE["size"], RECIPE["size"], 3))
        self.assertGreater(target.mean(), 0.01)


if __name__ == "__main__":
    unittest.main()

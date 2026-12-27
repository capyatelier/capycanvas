import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np
import torch

HERE = Path(__file__).parents[1]
sys.path.insert(0, str(HERE))
from examples import Library, make_example
from model import NOT_A_POINT, SelectionModel
from shrink import narrow, round_weights

RECIPE = json.loads((HERE / "recipe.json").read_text())


class Training(unittest.TestCase):
    def test_readme_names_only_files_that_exist_or_that_it_makes(self):
        made = {"weights/trained.safetensors", "weights/mine.safetensors", "result.json", "index.json"}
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

    def test_own_pictures_from_the_readme(self):
        index = json.loads(re.search(r"```json\n(.*?)```", (HERE / "README.md").read_text(), re.S)[1])
        changes = json.loads(re.search(r"train.py recipe.json '(.*?)'", (HERE / "README.md").read_text(), re.S)[1])
        with tempfile.TemporaryDirectory() as folder:
            y, x = np.mgrid[:600, :800]
            knight, helmet = np.hypot(y - 320, (x - 400) * 1.6) < 250, np.hypot(y - 140, x - 400) < 60
            cv2.imwrite(f"{folder}/knight.jpg", np.where((knight | helmet)[..., None], (60, 90, 200), (160, 150, 90)).astype(np.uint8))
            cv2.imwrite(f"{folder}/knight-outline.png", (knight | helmet) * np.uint8(255))
            cv2.imwrite(f"{folder}/knight-helmet.png", helmet * np.uint8(255))
            Path(folder, "index.json").write_text(json.dumps(index))
            library, rng = Library(folder, changes["mix"]), np.random.default_rng(1)
            image, target, trusted, earlier = make_example(library, RECIPE["size"], rng)
        self.assertEqual(image.shape, (RECIPE["size"], RECIPE["size"], 3))
        self.assertGreater(target.mean(), 0.01)


if __name__ == "__main__":
    unittest.main()

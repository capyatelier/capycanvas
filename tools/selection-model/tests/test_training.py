import json
import re
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import cv2
import numpy as np
import torch
from safetensors.torch import load_file, save_file

HERE = Path(__file__).parents[1]
sys.path.insert(0, str(HERE))
from blend import blended
from checker import EdgeChecker
from examples import FINDING_ODDS, FROM_NOTHING, PICTURED_TASK_ODDS, TASK_ODDS, TASKS, Library, exact_picture, frame, make_example, on_a_larger_page, shapes, small_mark_means_something_else
from export import tensors
from model import NOT_A_POINT, SelectionModel
from evaluate import outline_found
from selecting import outline_map
from shrink import round_weights, settled
from strokes import loose_stroke
from train import OUTLINE_POINTS, SCATTERED_POINTS, Painter, round_trained, score_guesses
from train_outline import MARGIN, distance_inside, outline_example, on_color_step, outline_cost

RECIPE, REFINER_RECIPE, OUTLINE_RECIPE = (json.loads((HERE / name).read_text()) for name in ("recipe.json", "refiner-recipe.json", "outline-recipe.json"))
VIEW = RECIPE["views"][0]
UNUSED = {"point_embeddings.2", "point_embeddings.3"}
NOTHING = dict(cutouts=[], backdrops=[], products={}, pictures=[])


def library_of(folder, **parts):
    Path(folder, "index.json").write_text(json.dumps(NOTHING | parts))
    return Library(folder)


class Training(unittest.TestCase):
    def test_readme_names_only_files_that_exist_or_that_it_makes(self):
        made = {"weights/refiner.safetensors", "weights/trained.safetensors", "weights/with-outlines.safetensors", "weights/unmoved.safetensors", "weights/blended.safetensors", "weights/mine.safetensors", "weights/mine-outlines.safetensors", "result.json", "index.json"}
        named = set(re.findall(r"[\w/-]+\.(?:py|json|txt|md|safetensors)", (HERE / "README.md").read_text()))
        self.assertEqual({name for name in named - made if not (HERE / name).exists()}, set())
        self.assertLessEqual({recipe["result"] for recipe in (RECIPE, REFINER_RECIPE, OUTLINE_RECIPE)}, made)

    def test_each_training_starts_from_the_one_before(self):
        self.assertEqual(OUTLINE_RECIPE["start"], RECIPE["result"])

    def test_training_leaves_the_reader_as_it_is(self):
        model = SelectionModel()
        round_trained(model, EdgeChecker(), RECIPE["bits"])
        self.assertFalse(any("parametrizations" in name for name in model.image_encoder.state_dict()))
        self.assertTrue(any("parametrizations" in name for name in model.mask_decoder.state_dict()))

    def test_pictures_without_a_filled_outline_are_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            cv2.imwrite(f"{folder}/plain.png", np.full((200, 200, 3), 90, np.uint8))
            Path(folder, "labels").mkdir()
            cv2.imwrite(f"{folder}/labels/line.png", cv2.rectangle(np.zeros((200, 200), np.uint8), (50, 50), (150, 150), 255, 1))
            library = library_of(folder, pictures=[dict(file="plain.png", look="photo", outlines=[dict(name="line", whole=None, beside=[])])])
            with self.assertRaisesRegex(ValueError, "filled"):
                make_example(library, VIEW["scored"], VIEW["input"], np.random.default_rng(1))
            with self.assertRaisesRegex(ValueError, "filled"):
                outline_example(library, OUTLINE_RECIPE | dict(size=256, composed=0, rough_moves=0), np.random.default_rng(1))

    def test_recipe_starts_from_the_included_weights(self):
        model = SelectionModel()
        model.load(HERE / RECIPE["start"])
        round_weights(model, RECIPE["bits"])
        with torch.inference_mode():
            guesses, ratings = model.decode(model.image_encoder(torch.zeros(1, 3, 768, 768)), torch.full((1, 2, 2), 300.0), torch.tensor([[1, NOT_A_POINT]]), -torch.ones(1, 1, 192, 192), 768, torch.zeros(1, 2, 192, 192))
        self.assertEqual((guesses.shape, ratings.shape), ((1, 4, 192, 192), (1, 4)))

    def test_layer_that_starts_empty_learns(self):
        torch.manual_seed(1)
        layer, wanted, seen = torch.nn.Sequential(torch.nn.Linear(64, 48)), torch.randn(48, 64), torch.randn(256, 64)
        torch.nn.init.zeros_(layer[0].weight)
        round_weights(layer, RECIPE["bits"])
        optimizer = torch.optim.AdamW(layer.parameters(), lr=0.01)
        for _ in range(300):
            optimizer.zero_grad()
            ((layer(seen) - seen @ wanted.T) ** 2).mean().backward()
            optimizer.step()
        self.assertGreater(torch.corrcoef(torch.stack([settled(layer)["0.weight"].flatten(), wanted.flatten()]))[0, 1], 0.9)

    def test_every_layer_that_shapes_an_answer_does_something(self):
        model = SelectionModel().eval()
        model.load(HERE / "weights/selection.safetensors")
        rng = np.random.default_rng(4)
        picture = torch.from_numpy(cv2.resize(rng.random((9, 9, 3)).astype(np.float32), (384, 384), interpolation=cv2.INTER_NEAREST)).permute(2, 0, 1)[None] * 4 - 2
        points, kinds, painted = torch.tensor([[[150.0, 170], [260, 300], [0, 0]]]), torch.tensor([[1, 0, NOT_A_POINT]]), torch.zeros(1, 2, 96, 96)
        painted[0, 0, 36:48, 32:44] = painted[0, 1, 70:80, 60:70] = 1
        with torch.inference_mode():
            reading = model.image_encoder(picture)
            answers = lambda: [part.clone() for held in (-8.0, 8.0) for part in model.decode(reading, points, kinds, torch.full((1, 1, 96, 96), held), 384, painted)]
            before, idle = answers(), []
            for name, module in [*model.prompt_encoder.named_modules(), *model.mask_decoder.named_modules()]:
                if isinstance(getattr(module, "weight", None), torch.nn.Parameter) and name not in UNUSED:
                    kept = module.weight.data.clone()
                    module.weight.data.zero_()
                    if max((part - was).abs().mean() for part, was in zip(answers(), before)) < 0.03:
                        idle.append(name)
                    module.weight.data.copy_(kept)
        self.assertEqual(idle, [])

    def test_guess_is_rated_by_the_whole_subject(self):
        guess, target = torch.full((1, 1, 64, 64), 6.0), torch.ones(1, 256, 256)
        points = torch.zeros(1, OUTLINE_POINTS + SCATTERED_POINTS, 2)
        for beyond, rating in ((0.0, 1.0), (3.0, 0.25)):
            *_, quality = score_guesses(guess, torch.zeros(1, 1), target, torch.ones(1, 256, 256), points, torch.tensor([beyond]))
            self.assertAlmostEqual(quality.item(), rating, places=3)

    def test_views_do_not_give_the_size_away(self):
        y, x = np.mgrid[:1000, :1000]
        nothing, sides = np.zeros((1000, 1000), np.float32), []
        for radius in (25, 350):
            wanted, rng = (np.hypot(y - 500, x - 500) < radius).astype(np.float32), np.random.default_rng(8)
            sides.append([max(frame(wanted, nothing, FINDING_ODDS, rng)[2:]) for _ in range(300)])
        self.assertAlmostEqual(np.median(sides[0]) / np.median(sides[1]), 1, delta=0.2)

    def test_small_things_on_large_pages_are_practiced(self):
        rng, page = np.random.default_rng(9), np.random.default_rng(2).random((600, 800, 3)).astype(np.float32)
        y, x = np.mgrid[:600, :800]
        wanted = (np.hypot(y - 300, x - 400) < 40).astype(np.float32)
        with tempfile.TemporaryDirectory() as folder:
            cv2.imwrite(f"{folder}/page.png", (page * 255).astype(np.uint8))
            library = SimpleNamespace(folder=Path(folder), choices={("photo", "whole"): [(dict(file="page.png"), None)]})
            layers = [on_a_larger_page(library, "photo", (page, wanted, np.ones_like(wanted), np.zeros_like(wanted)), rng) for _ in range(60)]
        shares = np.array([target.mean() for _, target, *_ in layers])
        self.assertLess(shares.min(), 0.0005)
        self.assertTrue(all(trusted.min() > 0.999 and earlier.max() == 0 for *_, trusted, earlier in layers))

    def test_practice_strokes_do_not_give_the_size_away(self):
        y, x = np.mgrid[:128, :128]
        small, large = (np.hypot(y - 64, x - 64) < radius for radius in (24, 60))
        spans = []
        for wanted in (small, large):
            rng = np.random.default_rng(6)
            strokes = [loose_stroke(np.zeros_like(wanted), wanted, np.zeros_like(wanted), rng) for _ in range(400)]
            spans.append(np.array([np.ptp(stroke.path, axis=0).max() + 2 * stroke.radius for stroke in strokes]))
        self.assertGreater((spans[1] < np.median(spans[0])).mean(), 0.25)
        self.assertGreater((spans[1] < 12).mean(), 0.1)

    def test_small_mark_never_has_two_meanings_in_one_kind_of_picture(self):
        for look_of in ("photo", "art", "drawing"):
            part, *wholes = (small_mark_means_something_else(look_of, task, False) for task in sorted(FROM_NOTHING, key=lambda task: task != "part"))
            self.assertEqual(wholes, [not part] * len(wholes))
        flat = np.full((768, 768, 3), 0.5, np.float32), np.ones((768, 768), np.float32), np.ones((768, 768), np.float32), np.zeros((768, 768), np.float32)
        with mock.patch("examples.composite", return_value=flat), mock.patch("examples.shapes", return_value=None):
            _, cutout = exact_picture(SimpleNamespace(products=None), "whole", 384, FINDING_ODDS, np.random.default_rng(5))
        self.assertTrue(small_mark_means_something_else("exact", "whole", cutout))
        y, x = np.mgrid[:512, :512]
        leaf = torch.from_numpy((np.hypot((y - 256) * 3, x - 256) < 230).astype(np.float32))[None].repeat(60, 1, 1)
        shortest = []
        for needs_a_long_stroke in (False, True):
            painter = Painter(leaf, torch.ones_like(leaf), torch.zeros_like(leaf), torch.full((60,), needs_a_long_stroke), 512, np.random.default_rng(8))
            blank = [number for number in painter.paint() if not painter.selected[number].any()]
            shortest.append(min(np.ptp(np.nonzero(painter.strokes[number][0])[1]) for number in blank))
        self.assertLess(shortest[0], 12)
        self.assertGreater(shortest[1], 45)

    def test_long_stroke_may_mean_a_whole_or_a_part(self):
        y, x = np.mgrid[:256, :256]
        bar = torch.from_numpy((np.abs(y - 128) < 20) & (np.abs(x - 128) < 110)).float()[None].expand(300, -1, -1)
        complete = {}
        for needed in (False, True):
            painter = Painter(bar, torch.ones_like(bar), torch.zeros_like(bar), torch.full((300,), needed), 256, np.random.default_rng(4))
            painter.selected[:] = False
            painter.paint()
            complete[needed] = np.mean([np.ptp(np.nonzero(area.any(0))[0]) > 40 for area, _ in painter.strokes])
        for look_of, odds in (("photo", PICTURED_TASK_ODDS), ("drawing", TASK_ODDS)):
            long = {task: odds[TASKS.index(task)] * complete[small_mark_means_something_else(look_of, task, False)] for task in FROM_NOTHING}
            self.assertTrue(0.15 < long["part"] / sum(long.values()) < 0.5, (look_of, long))

    def test_small_mark_is_never_taught_on_what_may_be_a_part(self):
        checked, unsure = (dict(name=name, whole=None, beside=[], shows=["thin"], unsure=unsure) for name, unsure in (("knight", False), ("glove", True)))
        with tempfile.TemporaryDirectory() as folder:
            library = library_of(folder, pictures=[dict(file="page.jpg", look="art", outlines=[checked, unsure])])
        names = {task: [outline["name"] for _, outline in library.choices["art", task]] for task in TASKS}
        for task in FROM_NOTHING:
            self.assertEqual("glove" in names[task], small_mark_means_something_else("art", task, False), task)
        self.assertEqual(names["whole"], ["knight"])
        self.assertIn("glove", names["part"])

    def test_flat_shapes_have_one_whole_shape_to_select(self):
        rng = np.random.default_rng(3)
        for task in ("whole", "part", "add", "take off"):
            image, target, trusted, earlier = shapes(task, rng)
            self.assertEqual((image.shape[:2], trusted.min()), (target.shape, 1))
            self.assertEqual(((target > earlier).any(), (target < earlier).any()), (task != "take off", task == "take off"))

    def test_lasso_training_skips_places_that_are_not_trusted(self):
        with tempfile.TemporaryDirectory() as folder:
            Path(folder, "labels").mkdir()
            y, x = np.mgrid[:400, :400]
            subject, trusted = np.hypot(y - 200, x - 200) < 120, np.hypot(y - 200, x - 200) > 60
            cv2.imwrite(f"{folder}/ball.png", np.where(subject[..., None], 200, 60).astype(np.uint8).repeat(3, -1))
            for name, trust in (("sure", trusted | True), ("unsure", trusted)):
                cv2.imwrite(f"{folder}/labels/{name}.png", np.hstack([subject, trust]) * np.uint8(255))
                library = library_of(folder, pictures=[dict(file="ball.png", look="photo", outlines=[dict(name=name, frame=[0, 0, 400, 400], whole=None, beside=[])])])
                *_, known, _ = outline_example(library, OUTLINE_RECIPE | dict(size=256, composed=0, parts=0), np.random.default_rng(2))
                self.assertEqual(known[MARGIN:-MARGIN, MARGIN:-MARGIN].all(), name == "sure")

    def test_library_without_subjects_is_refused(self):
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(ValueError, "usable subject"):
            make_example(library_of(folder), VIEW["scored"], VIEW["input"], np.random.default_rng(1))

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
        self.assertGreater(outline_found(outline_map(model, picture, OUTLINE_RECIPE["size"]), away < 200), 0.95)

    def test_weights_without_the_outline_part_export_none(self):
        with tempfile.TemporaryDirectory() as folder:
            kept = {name: values for name, values in load_file(HERE / "weights/selection.safetensors").items() if "outline_decoder" not in name}
            save_file(kept, f"{folder}/earlier.safetensors")
            model = SelectionModel()
            model.load(f"{folder}/earlier.safetensors")
        with torch.no_grad():
            self.assertEqual([name for name, _ in tensors(model) if "outline_decoder" in name], [])

    def test_blend_averages_what_the_trainings_changed(self):
        parts = [{"reader": torch.tensor([0.1, 3.0]).half(), "guesses": torch.tensor([value]).half()} for value in (1.0, 5.0, 6.0)]
        self.assertTrue(torch.equal(blended(parts, (1, 1, 1))["reader"], parts[0]["reader"]))
        self.assertEqual(blended(parts, (1, 1, 1))["guesses"].item(), 4)
        self.assertEqual(blended(parts[:2], (0.25, 0.75))["guesses"].item(), 4)
        with self.assertRaises(ValueError):
            blended([parts[0], {"reader": parts[1]["reader"]}], (1, 1))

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
        changes, outline_changes = (json.loads(re.search(rf"your own pictures.*?{command} '(.*?)'", (HERE / "README.md").read_text(), re.S)[1]) for command in ("train.py recipe.json", "train_outline.py outline-recipe.json"))
        with tempfile.TemporaryDirectory() as folder:
            y, x = np.mgrid[:600, :800]
            knight, helmet = np.hypot(y - 320, (x - 400) * 1.6) < 250, np.hypot(y - 140, x - 400) < 60
            cv2.imwrite(f"{folder}/knight.jpg", np.where((knight | helmet)[..., None], (60, 90, 200), (160, 150, 90)).astype(np.uint8))
            Path(folder, "labels").mkdir()
            cv2.imwrite(f"{folder}/labels/knight.png", (knight | helmet) * np.uint8(255))
            cv2.imwrite(f"{folder}/labels/helmet.png", helmet * np.uint8(255))
            Path(folder, "index.json").write_text(json.dumps(index))
            library, rng = Library(folder), np.random.default_rng(1)
            image, target, *_ = make_example(library, VIEW["scored"], VIEW["input"], rng)
            picture, *_ = outline_example(library, OUTLINE_RECIPE | outline_changes, rng)
        self.assertEqual(outline_changes["start"], changes["result"])
        self.assertEqual(picture.shape, (OUTLINE_RECIPE["size"], OUTLINE_RECIPE["size"], 3))
        self.assertEqual(image.shape, (VIEW["scored"], VIEW["scored"], 3))
        self.assertGreater(target.mean(), 0.01)


if __name__ == "__main__":
    unittest.main()

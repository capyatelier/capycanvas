import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

import cv2
import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).parents[1]))
import edge
from selecting import FIRST_INPUT, LAST_INPUT, LATER_INPUT, PaintedSelection, Square, first_square
from strokes import Stroke

class KnowsColors(torch.nn.Module):
    def __init__(self):
        super().__init__()
        self.nothing, self.sizes, self.hints = False, [], []

    def image_encoder(self, pixels):
        self.sizes.append(pixels.shape[-1])
        return torch.nn.functional.avg_pool2d(pixels[:, :1] - pixels[:, 2:], 4)

    def decode(self, warmth, where, kind, previous, size, painted):
        self.hints.append(SimpleNamespace(points=where[0].numpy(), kinds=kind[0].tolist(), previous=previous[0, 0].numpy(), painted=painted[0].numpy()))
        guess = warmth.clamp(-1, 1) * 6
        return (-guess.abs() - 1 if self.nothing else guess).expand(1, 4, -1, -1), torch.zeros(1, 4)


def picture(height=1000, width=4096):
    y, x = np.mgrid[:height, :width]
    middle = np.hypot((x - 1200) / 700, (y - 500) / 330) + 0.06 * np.sin(np.arctan2(y - 500, x - 1200) * 7)
    subject = middle < 1
    rng = np.random.default_rng(1)
    image = np.where(subject[..., None], (190, 120, 70), (70, 110, 160)) + rng.normal(0, 6, (height, width, 1))
    return image.clip(0, 255).astype(np.uint8), subject


def line_of(area):
    return area & ~cv2.erode(area.astype(np.uint8), np.ones((3, 3), np.uint8)).astype(bool)


class Strokes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image, cls.subject = picture()

    def selection(self):
        self.model = KnowsColors()
        return PaintedSelection(self.model, self.image)

    def test_large_picture_gets_its_line_at_full_size(self):
        selection = self.selection()
        selection.paint(Stroke(np.array([[900, 480], [1500, 520]], np.float32), 60, True))
        away = cv2.distanceTransform((~line_of(self.subject)).astype(np.uint8), cv2.DIST_L2, 5)[line_of(selection.selected)]
        self.assertGreater((away <= 2).mean(), 0.97)

    def test_adding_only_adds_and_subtracting_only_subtracts(self):
        selection = self.selection()
        yy, xx = np.mgrid[: self.subject.shape[0], : self.subject.shape[1]]
        elsewhere = np.clip(200 - np.hypot(yy - 300, xx - 3500), 0, 100) / 100
        selection.coverage = elsewhere.astype(np.float32)
        selection.paint(Stroke(np.array([[1000, 500]], np.float32), 40, True))
        added = selection.coverage.copy()
        self.assertTrue((added >= elsewhere - 1e-6).all())
        self.assertTrue((added[:, 2800:] == elsewhere[:, 2800:].astype(np.float32)).all())
        self.model.nothing = True
        selection.paint(Stroke(np.array([[1000, 500]], np.float32), 40, False))
        self.assertTrue((selection.coverage <= added).all())
        self.assertFalse(selection.selected[:, :2500].any())
        self.assertTrue((selection.coverage[:, 2800:] == added[:, 2800:]).all())

    def test_soft_edges_leave_no_rim_behind(self):
        selection = self.selection()
        selection.coverage = cv2.GaussianBlur(self.subject.astype(np.float32), (3, 3), 0)
        self.model.nothing = True
        selection.paint(Stroke(np.array([[1000, 500], [1400, 500]], np.float32), 50, False))
        self.assertEqual(selection.coverage.max(), 0)

    def test_latest_stroke_replaces_an_opposite_one(self):
        selection = self.selection()
        place = np.array([[1200.7, 500.7]], np.float32)
        selection.paint(Stroke(place, 0.6, True))
        selection.paint(Stroke(place, 0.6, False))
        self.assertEqual(self.model.hints[-1].kinds, [0, -1])
        self.assertFalse((selection.painted[0] & selection.painted[1]).any())

    def test_next_answer_starts_from_the_finished_line(self):
        selection = self.selection()
        selection.paint(Stroke(np.array([[1200, 500]], np.float32), 40, True))
        finished = selection.coverage.copy()
        stroke = Stroke(np.array([[1100, 500]], np.float32), 40, True)
        asked = len(self.model.hints)
        selection.paint(stroke)
        square = first_square(stroke, selection.page)
        shown = self.model.hints[asked].previous[: square.grid[1], : square.grid[0]]
        np.testing.assert_allclose(shown, square.shrink(finished) * 16 - 8, atol=1e-4)

    def test_small_subject_is_read_up_close_and_only_there(self):
        image = np.full((3000, 4000, 3), (70, 110, 160), np.uint8)
        subject = np.zeros(image.shape[:2], bool)
        subject[1400:1480, 2000:2060] = True
        image[subject], image[:, :1500] = (190, 120, 70), (190, 120, 70)
        self.model = KnowsColors()
        selection = PaintedSelection(self.model, image)
        selection.paint(Stroke(np.array([[2020, 1430], [2040, 1450]], np.float32), 8, True))
        self.assertEqual(self.model.sizes[0], FIRST_INPUT)
        self.assertGreater((selection.selected & subject).sum() / (selection.selected | subject).sum(), 0.95)
        self.assertLess(max(max(square.lengths) for square in selection.readings), 400)

    def test_large_subject_is_followed_to_its_end(self):
        selection = self.selection()
        selection.paint(Stroke(np.array([[1000, 450], [1040, 460]], np.float32), 10, True))
        self.assertEqual(self.model.sizes, [FIRST_INPUT] + [LATER_INPUT] * (len(self.model.sizes) - 2) + [LAST_INPUT])
        self.assertGreater((selection.selected & self.subject).sum() / (selection.selected | self.subject).sum(), 0.98)

    def test_wider_look_keeps_what_the_closer_one_saw(self):
        page, wide = (4000, 3000), np.zeros((96, 96), np.float32)
        close = Square.around((2000, 1500), 320, page, FIRST_INPUT)
        wider = Square.around((2000, 1500), 640, page, LATER_INPUT)
        guess = np.full(close.grid[::-1], 5, np.float32)
        seen = close.seen_from(wider, guess)
        self.assertEqual(seen.shape, wide.shape)
        self.assertEqual((np.nanmin(seen), np.nanmax(seen)), (5, 5))
        self.assertAlmostEqual(float((~np.isnan(seen)).mean()), 0.25, delta=0.02)

    def test_thin_picture(self):
        line = edge.exact_line(np.zeros((1, 4096, 3), np.uint8), np.ones((1, 4096), np.float32), np.zeros((2, 1, 4096), bool))
        self.assertEqual(line.shape, (1, 4096))


if __name__ == "__main__":
    unittest.main()

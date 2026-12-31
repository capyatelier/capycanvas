import sys
import unittest
from pathlib import Path
from types import SimpleNamespace

import cv2
import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).parents[1]))
import edge
from selecting import FINDING_INPUT, LAST_INPUT, PAGE_INPUT, PaintedSelection, Square, last_square, stroke_change, views, worth_framing
from strokes import Stroke

class KnowsColors(torch.nn.Module):
    def __init__(self):
        super().__init__()
        self.nothing, self.sizes, self.hints, self.rated = False, [], [], lambda guess: 0.0

    def image_encoder(self, pixels):
        self.sizes.append(max(pixels.shape[-2:]))
        return None, torch.nn.functional.avg_pool2d(pixels[:, :1] - pixels[:, 2:], 4)

    def decode(self, reading, where, kind, previous, size, painted):
        self.hints.append(SimpleNamespace(points=where[0].numpy(), kinds=kind[0].tolist(), previous=previous[0, 0].numpy(), painted=painted[0].numpy()))
        guess = reading[1].clamp(-1, 1) * 6
        return (-guess.abs() - 1 if self.nothing else guess).expand(1, 4, -1, -1), torch.full((1, 4), self.rated(guess))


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
        square = views(stroke, selection.page)[0]
        shown = self.model.hints[asked].previous[: square.grid[1], : square.grid[0]]
        np.testing.assert_allclose(shown, square.shrink(finished) * 16 - 8, atol=1e-4)

    def test_dab_reaches_past_the_selection_only_while_everything_was_added(self):
        thing, selected, dab = (np.zeros((5, 30), bool) for _ in range(3))
        thing[1:4, 2:28] = selected[1:4, 12:18] = dab[2, 4] = True
        added = lambda only_added: stroke_change(selected, thing, dab, True, np.zeros((2, 5, 30), bool), only_added)
        rest = thing & ~selected
        thing[0, 12:18] = True
        np.testing.assert_array_equal(added(True), rest)
        self.assertFalse(added(False)[:, 18:].any())
        self.assertTrue(added(False)[1:4, 2:12].all())

    def test_only_what_the_dab_reaches_and_solid_sure_parts_are_framed(self):
        rim, horn, far, dab = (np.zeros((12, 30), bool) for _ in range(4))
        rim[2, 2:20] = rim[9, 2:20] = rim[2:10, 2] = horn[5, 22:28] = dab[5, 24] = far[5:7, 5:7] = True
        change = rim | horn | far
        np.testing.assert_array_equal(worth_framing(change, dab, np.where(change, 6.0, -6.0)), horn | far)
        np.testing.assert_array_equal(worth_framing(change, dab, np.where(change, 0.5, -6.0)), horn)

    def small_subject(self):
        image = np.full((3000, 4248, 3), (70, 110, 160), np.uint8)
        subject = np.zeros(image.shape[:2], bool)
        subject[1400:1480, 2000:2060] = True
        image[subject], image[:, :1500] = (190, 120, 70), (190, 120, 70)
        return PaintedSelection(KnowsColors(), image), subject

    def test_small_subject_on_a_large_page_gets_its_line_at_full_size(self):
        selection, subject = self.small_subject()
        selection.paint(Stroke(np.array([[2020, 1430], [2040, 1450]], np.float32), 8, True))
        self.assertGreater((selection.selected & subject).sum() / (selection.selected | subject).sum(), 0.95)

    def test_first_view_is_the_whole_page_and_the_next_ones_halve(self):
        for page in ((4248, 2832), (2732, 1808), (1000, 8000), (300, 200)):
            found = views(Stroke(np.array([[150, 100]], np.float32), 8, True), page)
            self.assertEqual((found[0].corner, found[0].lengths), ((0, 0), page))
            self.assertEqual([max(square.lengths) for square in found], [round(max(page) / 2**step) for step in range(len(found))])
            self.assertTrue(len(found) == 1 or max(found[-1].lengths) > 160)

    def test_answer_that_runs_out_of_its_view_loses_to_a_whole_one(self):
        selection = self.selection()
        selection.model.rated = lambda guess: float((guess > 0).float().mean())
        selection.paint(Stroke(np.array([[1000, 450], [1040, 460]], np.float32), 10, True))
        self.assertGreater((selection.selected & self.subject).sum() / (selection.selected | self.subject).sum(), 0.98)

    def test_looking_stops_at_a_whole_answer_that_is_sure(self):
        stroke = Stroke(np.array([[1000, 450], [1040, 460]], np.float32), 10, True)
        for rating, looks in ((0.95, 1), (0.5, len(views(stroke, self.image.shape[1::-1])))):
            selection = self.selection()
            selection.model.rated = lambda guess: rating
            selection.paint(stroke)
            self.assertEqual(selection.model.sizes[:-1], [PAGE_INPUT, *[FINDING_INPUT] * (looks - 1)])

    def test_taking_away_reaches_the_ends_of_a_strip_too_thin_for_the_whole_page(self):
        selection = PaintedSelection(KnowsColors(), np.zeros((2880, 3840, 3), np.uint8))
        selection.model.nothing, selection.model.rated = True, lambda guess: 0.9
        selection.coverage[1432:1448, 1520:2320] = 1
        selection.paint(Stroke(np.array([[1920, 1440]], np.float32), 8, False))
        self.assertFalse(selection.selected.any())

    def test_closer_look_that_cuts_the_found_thing_off_is_not_taken(self):
        selection = PaintedSelection(KnowsColors(), np.zeros((2880, 3840, 3), np.uint8))

        def look(square):
            closer, (width, height) = square.input > FINDING_INPUT and square.lengths != selection.page, square.grid
            y, x = (np.mgrid[:height, :width] + 0.5) * max(square.lengths) / max(square.grid)
            inside = (abs(x + square.corner[0] - 1920) < 400) & ((abs(y + square.corner[1] - 1440) < 400) | closer)
            return [(1.95 if closer else 1.9, np.where(inside, 6, -6).astype(np.float32), inside)]

        selection.look = look
        selection.paint(Stroke(np.array([[1920, 1440]], np.float32), 8, True))
        rows = np.flatnonzero(selection.selected.any(1))
        self.assertLess(max(abs(rows[0] - 1040), abs(rows[-1] - 1840)), 16)

    def test_narrow_part_that_leaves_the_view_gets_one_wider_look(self):
        for long in (True, False):
            selection, looked = PaintedSelection(KnowsColors(), np.zeros((3000, 4000, 3), np.uint8)), []

            def look(square):
                looked.append(square)
                width, height = square.grid
                y, x = (np.mgrid[:height, :width] + 0.5) * max(square.lengths) / max(square.grid) + np.array(square.corner[::-1])[:, None, None]
                inside = (abs(x - 2000) < 200) & (abs(y - 1500) < 200) | long & (abs(x - 2000) < 12) & (abs(y - 1745) < 45)
                return [(1.95 if max(square.lengths) == 500 else 1, np.where(inside, 6, -6).astype(np.float32), inside)]

            selection.look = look
            selection.paint(Stroke(np.array([[2000, 1500]], np.float32), 8, True))
            self.assertEqual(max(looked[-1].lengths) > 500, long)
            self.assertLess(abs(np.flatnonzero(selection.selected.any(1))[-1] - (1789 if long else 1699)), 8)

    def test_closer_look_that_runs_out_never_replaces_the_found_thing(self):
        selection = PaintedSelection(KnowsColors(), np.zeros((2880, 3840, 3), np.uint8))

        def look(square):
            closer, (width, height) = square.input > FINDING_INPUT and square.lengths != selection.page, square.grid
            y, x = (np.mgrid[:height, :width] + 0.5) * max(square.lengths) / max(square.grid)
            found = (max(square.lengths) == 960) & (abs(y + square.corner[1] - 1440) < 200)
            inside = closer | found & (x + square.corner[0] > 1700)
            return [(1.95 if closer else 1.7, np.where(inside, 6, -6).astype(np.float32), inside)]

        selection.look = look
        selection.paint(Stroke(np.array([[1920, 1440]], np.float32), 8, True))
        rows = np.flatnonzero(selection.selected.any(1))
        self.assertLess(max(abs(rows[0] - 1240), abs(rows[-1] - 1640)), 16)

    def test_view_moves_after_a_thing_that_lies_to_one_side_of_the_pen(self):
        selection, looked = PaintedSelection(KnowsColors(), np.zeros((2880, 3840, 3), np.uint8)), []

        def look(square):
            looked.append(square)
            (width, height), whole = square.grid, max(square.lengths) == 3840
            y, x = (np.mgrid[:height, :width] + 0.5) * max(square.lengths) / max(square.grid)
            thing = (abs(x + square.corner[0] - 1220) < 760) & (abs(y + square.corner[1] - 1440) < 300)
            inside = (abs(x + square.corner[0] - 1920) < 100) & (abs(y + square.corner[1] - 1440) < 100) if whole else thing
            return [(1.2 if whole else 1.9, np.where(inside, 6, -6).astype(np.float32), inside)]

        selection.look = look
        selection.paint(Stroke(np.array([[1920, 1440]], np.float32), 8, True))
        columns = np.flatnonzero(selection.selected.any(0))
        self.assertLess(max(abs(columns[0] - 460), abs(columns[-1] - 1980)), 16)
        self.assertLess(looked[2].corner[0], looked[1].corner[0])
        self.assertEqual(looked[2].lengths, looked[1].lengths)
        self.assertLess(len(looked), 5)

    def test_moved_view_keeps_the_stroke_and_stays_when_both_sides_are_open(self):
        page, stroke = (4096, 4096), Stroke(np.array([[2048, 2048]], np.float32), 8, True)
        square = views(stroke, page)[1]
        change = np.zeros(square.grid[::-1], bool)
        change[40:56, :50] = True
        moved = square.moved_after(change, stroke, page)
        self.assertLess(moved.corner[0], square.corner[0])
        self.assertEqual(moved.corner[1], square.corner[1])
        self.assertGreater(moved.corner[0] + moved.lengths[0], 2056)
        change[40:56] = True
        self.assertEqual(square.moved_after(change, stroke, page), square)

    def test_page_edge_does_not_count_as_running_out(self):
        page, change = (4096, 1000), np.zeros((96, 96), bool)
        change[:, :30] = True
        self.assertFalse(Square((0, 0), (1000, 1000), FINDING_INPUT).runs_out(change, page))
        self.assertTrue(Square((500, 0), (1000, 1000), FINDING_INPUT).runs_out(change, page))

    def test_last_look_reads_the_pixels_of_the_page_and_only_when_that_is_closer(self):
        page, stroke = (4248, 2832), Stroke(np.array([[2000, 1400]], np.float32), 8, True)
        whole = views(stroke, page)[0]
        change = np.zeros(whole.grid[::-1], bool)
        for reach, side in ((3, FINDING_INPUT), (18, 672), (80, LAST_INPUT)):
            change[:] = False
            change[int(1400 / whole.cell[1]) :][:reach, int(2000 / whole.cell[0]) - reach // 2 :][:, :reach] = True
            self.assertEqual(last_square(whole, change, stroke, page).input, side)
        close = Square.around((2000, 1400), 400, page)
        filled = np.pad(np.ones(np.subtract(close.grid[::-1], 2), bool), 1)
        self.assertIsNone(last_square(close, filled, stroke, page))

    def test_undecided_area_between_two_sure_ones_settles_without_stripes(self):
        y, x = np.mgrid[:160, :160]
        guess = np.where((y > 62) & (y < 98), np.where((x % 3 == 1) & (y % 3 == 1), 2.4, -2.4), 6.0)
        guess[:, :12] = guess[:, 148:] = -6
        line = edge.exact_line(np.full((160, 160, 3), 150, np.uint8), guess.astype(np.float32), np.zeros((2, 160, 160), bool))
        self.assertFalse(((line[1:-1] != line[:-2]) & (line[1:-1] != line[2:])).any())

    def test_thin_picture(self):
        line = edge.exact_line(np.zeros((1, 4096, 3), np.uint8), np.ones((1, 4096), np.float32), np.zeros((2, 1, 4096), bool))
        self.assertEqual(line.shape, (1, 4096))


if __name__ == "__main__":
    unittest.main()

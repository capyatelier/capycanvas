import sys
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parents[1]))
from labels import FIRST_SIDE, SIDE, fine_label, first_label, shown_parts

SURE, FAINT = 255, 160


def block(side, *corners):
    area = np.zeros((side, side), bool)
    for top, left, bottom, right in corners:
        area[top * side // 256 : bottom * side // 256, left * side // 256 : right * side // 256] = True
    return area


def as_looks(area, count=1):
    return np.repeat(np.where(area, 255, 0).astype(np.uint8)[..., None], count, -1)


class Labels(unittest.TestCase):
    subject = (60, 60, 190, 150)

    def label(self, first, refined, strength=SURE):
        pixels = np.where(first(SIDE), 255, 0)
        pixels[refined(SIDE) & ~first(SIDE)] = strength
        pixels[first(SIDE) & ~refined(SIDE)] = 255 - strength
        return fine_label(as_looks(first(FIRST_SIDE)), pixels.astype(np.uint8), 1024)

    def test_edge_follows_the_refined_outline(self):
        first, refined = (lambda side, right=right: block(side, (60, 60, 190, right)) for right in (150, 152))
        target, trusted = self.label(first, refined)
        np.testing.assert_array_equal(target > 0.5, refined(SIDE))
        self.assertEqual(trusted.min(), 1)

    def test_thin_part_the_refiner_is_sure_of_is_added(self):
        first, refined = lambda side: block(side, self.subject), lambda side: block(side, self.subject, (100, 150, 104, 220))
        target, _ = self.label(first, refined)
        self.assertTrue((target[201:207, 310:430] > 0.5).all())

    def test_faint_change_far_from_the_line_is_refused(self):
        first, refined = lambda side: block(side, self.subject), lambda side: block(side, self.subject, (100, 150, 104, 220))
        target, _ = self.label(first, refined, FAINT)
        self.assertLess(target[201:207, 330:430].max(), 0.01)

    def test_large_sure_change_is_not_trusted(self):
        first, refined = lambda side: block(side, self.subject), lambda side: block(side, self.subject, (80, 150, 170, 230))
        _, trusted = self.label(first, refined)
        self.assertEqual(trusted[170:330, 330:450].max(), 0)
        self.assertEqual(trusted[200:300, 140:250].min(), 1)

    def test_gap_that_was_open_stays_open(self):
        first, refined = lambda side: block(side, (60, 60, 190, 120), (60, 126, 190, 190)), lambda side: block(side, (60, 60, 190, 190))
        target, _ = self.label(first, refined)
        self.assertLess(target[130:370, 244:248].max(), 0.01)

    def test_places_where_the_looks_disagree_are_not_trusted(self):
        looks = as_looks(block(FIRST_SIDE, self.subject), 3)
        looks[100:140, 160:200, 0] = 255
        subject, trusted = first_label(looks)
        self.assertFalse(subject[100:140, 160:200].any())
        self.assertLess(trusted[100:140, 160:200].max(), 0.01)
        self.assertGreater(trusted[80:180, 70:140].min(), 0.99)

    def test_picture_shows_its_gaps_pockets_and_thin_parts(self):
        plain = block(FIRST_SIDE, self.subject)
        self.assertFalse(any(part.any() for part in shown_parts(plain).values()))
        changes = {"open gap": (block(FIRST_SIDE, (60, 100, 130, 108)), False), "closed pocket": (block(FIRST_SIDE, (100, 100, 112, 112)), False), "thin": (block(FIRST_SIDE, (100, 150, 106, 220)), True)}
        for name, (place, solid) in changes.items():
            parts = shown_parts(np.where(place, solid, plain))
            self.assertEqual([other for other, part in parts.items() if part.any()], [name])
            self.assertGreater((parts[name] & place).sum(), 0.8 * parts[name].sum())


if __name__ == "__main__":
    unittest.main()

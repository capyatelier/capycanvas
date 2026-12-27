import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1]))
from sources import ARTWORKS, CUTOUTS, LISTS, PHOTOS, held_out, outlines, picture, records

CLEARED = {PHOTOS: {"CC BY 2.0"}, ARTWORKS: {"CC0", "Public Domain Mark"}}


class Sources(unittest.TestCase):
    def test_every_picture_is_cleared_and_listed_once(self):
        for source in (PHOTOS, ARTWORKS, CUTOUTS):
            files = [picture(source, record) for record in records(source)]
            self.assertEqual(len(files), len(set(files)), source)
        for source, licenses in CLEARED.items():
            self.assertEqual({record["license"] for record in records(source)}, licenses)
        self.assertEqual({record["pack"] for record in records(CUTOUTS)}, {"fluent", "kenney"})

    def test_every_photo_names_its_author_and_page(self):
        for record in records(PHOTOS):
            self.assertTrue(record["author"] and record["page"].startswith("https://"), record["id"])

    def test_scores_use_only_pictures_by_makers_kept_out_of_training(self):
        kept_out = {picture(source, record) for source in (PHOTOS, ARTWORKS) for record in records(source) if held_out(source, record)}
        self.assertLessEqual({record["picture"] for record in records("test")}, kept_out)

    def test_every_scored_outline_belongs_to_its_picture_and_is_kept(self):
        listed = {picture(PHOTOS, record): {outline["file"] for outline in outlines(record)} for record in records(PHOTOS)}
        for test in records("test"):
            for outline in filter(None, (test["outline"], test["whole"])):
                kept = (LISTS / "test-outlines" / Path(outline).name).exists() and Path(outline).name.startswith(Path(test["picture"]).stem)
                self.assertTrue(kept or outline in listed.get(test["picture"], ()), test)

    def test_final_pictures_are_not_used_for_tuning(self):
        sets = {name: {test["picture"] for test in records("test") if test["set"] == name} for name in ("tuning", "final")}
        self.assertFalse(sets["tuning"] & sets["final"])


if __name__ == "__main__":
    unittest.main()

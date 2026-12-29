import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parents[1]))
from sources import ARTWORKS, CUTOUTS, LISTS, PHOTOS, PRODUCTS, held_out, outlines, picture, records, training_pictures

CLEARED = {PHOTOS: {"CC BY 2.0"}, ARTWORKS: {"CC0", "Public Domain Mark"}, PRODUCTS: {"CC BY 4.0"}}
MOST_LOOKED_AT_THREE_TIMES = 1500


class Sources(unittest.TestCase):
    def test_every_picture_is_cleared_and_listed_once(self):
        for source in (PHOTOS, ARTWORKS, CUTOUTS, PRODUCTS):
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

    def test_no_scored_picture_is_trained_on(self):
        self.assertFalse({record["picture"] for record in records("test")} & {chosen["file"] for chosen in training_pictures()})

    def test_earlier_boxes_belong_to_listed_pictures_and_lie_inside_them(self):
        subjects = {picture(source, record) for source in (PHOTOS, ARTWORKS) for record in records(source) if record.get("use") != "background"}
        earlier = records("subjects")
        self.assertLessEqual({record["picture"] for record in earlier}, subjects)
        self.assertEqual(sum(record["looks"] == "3" for record in earlier), MOST_LOOKED_AT_THREE_TIMES)
        for chosen in training_pictures():
            for left, top, right, bottom in chosen["boxes"] or []:
                self.assertTrue(0 <= left < right <= 1 and 0 <= top < bottom <= 1, chosen["file"])

    def test_new_pictures_get_their_subjects_from_people_or_the_model(self):
        for chosen in training_pictures():
            sources = [chosen["boxes"] is not None, bool(chosen["outlines"]), chosen["look"] == "art" and chosen["boxes"] is None]
            self.assertEqual(sum(sources), 1, chosen["file"])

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

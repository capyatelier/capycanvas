import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import bench
import bench_builds
import bench_fixtures

CHAIN = json.loads(bench.CHAIN.read_text())
GIGAPIXEL_CHAIN = bench.CHAIN.with_name("bench-gigapixel.json")
GIGAPIXEL = json.loads(GIGAPIXEL_CHAIN.read_text())


def order(entries):
    return [(entry["version"], entry["pass"], entry["cold"]) for entry in entries]


class PassOrderTest(unittest.TestCase):
    def test_two_versions_run_a_b_b_a_with_cold_first_passes(self):
        self.assertEqual(order(bench.pass_order(["A", "B"], 2)), [("A", 1, True), ("B", 1, True), ("B", 2, False), ("A", 2, False)])

    def test_three_versions_mirror(self):
        self.assertEqual([version for version, _, _ in order(bench.pass_order(["A", "B", "C"], 2))], list("ABCCBA"))

    def test_quick_runs_one_warm_pass_per_version(self):
        self.assertEqual(order(bench.pass_order(["A", "B"], 1, quick=True)), [("A", 1, False), ("B", 1, False)])

    def test_more_passes_keep_alternating(self):
        self.assertEqual(order(bench.pass_order(["A", "B"], 3)),
                         [("A", 1, True), ("B", 1, True), ("B", 2, False), ("A", 2, False), ("A", 3, False), ("B", 3, False)])


class ParseVersionsTest(unittest.TestCase):
    def test_a_version_is_a_ref_with_an_optional_label(self):
        self.assertEqual(bench.parse_versions("origin/main~3, base=origin/main"),
                         [{"ref": "origin/main~3", "label": None}, {"ref": "origin/main", "label": "base"}])


class StepClosureTest(unittest.TestCase):
    def closure(self, *wanted):
        return bench.step_closure(CHAIN["steps"], list(wanted))

    def test_step_needs_launch_and_most_recent_open(self):
        self.assertEqual(self.closure("heavy.draw"), ["launch", "open.heavy", "heavy.draw"])
        self.assertEqual(self.closure("draw.liquify"), ["launch", "open.photo", "draw.liquify"])
        self.assertEqual(self.closure("vector.pan", "undo"), ["launch", "open.photo", "undo", "open.vector", "vector.pan"])

    def test_open_needs_only_launch(self):
        self.assertEqual(self.closure("open.heavy"), ["launch", "open.heavy"])

    def test_tab_switch_needs_both_documents(self):
        self.assertEqual(self.closure("switch.tab"), ["launch", "open.photo", "open.heavy", "switch.tab"])

    def test_unknown_step_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "draw.nothing"):
            self.closure("draw.nothing")

    def test_gigapixel_steps_need_their_own_document(self):
        self.assertEqual(bench.step_closure(GIGAPIXEL["steps"], ["pano.fill", "layers.opacity"]),
                         ["launch", "open.panorama", "pano.fill", "open.layers", "layers.opacity"])
        self.assertEqual(bench.step_closure(GIGAPIXEL["steps"], ["switch.tab"]), ["launch", "open.panorama", "open.layers", "switch.tab"])


class GigapixelChainTest(unittest.TestCase):
    def test_chain_opens_both_gigapixel_fixtures_once_and_reopens_the_saved_layers(self):
        opens = [(step["id"], step["document"], step.get("reopen", False)) for step in GIGAPIXEL["steps"] if step["do"] == "open"]
        self.assertEqual(opens, [("open.square", "square", False), ("square.reopen", "square", True), ("open.panorama", "panorama", False),
                                 ("open.layers", "layers", False), ("reopen.layers", "layers", True)])
        self.assertEqual(GIGAPIXEL["steps"][1]["id"], "open.square")
        self.assertEqual({document["fixture"] for document in GIGAPIXEL["documents"].values()}, set(bench_fixtures.GIGAPIXEL))
        self.assertEqual(GIGAPIXEL["passes"], 1)
        anchored = [step["id"] for step in GIGAPIXEL["steps"] if step.get("anchor")]
        self.assertEqual(anchored, ["square.zoom-corner", "square.draw-corner", "pano.zoom-edge", "pano.pan-edge", "pano.draw-edge"])

    def test_documents_come_from_fixtures_or_the_photo(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("giga-square.jpg", "giga-panorama.png", "giga-layers.capy", "photo.jpg"):
                (root / name).write_bytes(name.encode())
            self.assertEqual(bench.document_files(GIGAPIXEL, None, None, root),
                             {"square": root / "giga-square.jpg", "panorama": root / "giga-panorama.png", "layers": root / "giga-layers.capy"})
            self.assertEqual(bench.document_files(CHAIN, ["launch", "open.photo"], root / "photo.jpg", None), {"photo": root / "photo.jpg"})
            with self.assertRaisesRegex(ValueError, r"heavy \(--fixtures DIR with heavy.capy\), vector"):
                bench.document_files(CHAIN, None, root / "photo.jpg", None)
            with self.assertRaisesRegex(ValueError, r"photo \(--photo\)"):
                bench.document_files(CHAIN, None, None, root)

    def test_documents_follow_the_chain_and_the_tier_canvas(self):
        files = {"giga-square": Path("/f/giga-square.jpg"), "heavy": Path("/f/heavy.capy")}
        with patch.object(bench_fixtures, "fixture", side_effect=lambda name, width, height: files[name]), \
                patch.object(bench_fixtures, "tier_photo", return_value=Path("/p/photo.jpg")):
            self.assertEqual(bench_fixtures.documents(CHAIN, ["launch", "open.photo", "open.heavy"], "low"),
                             {"photo": Path("/p/photo.jpg"), "heavy": Path("/f/heavy.capy")})

    def test_free_disk_must_hold_the_documents_and_the_chain_reserve(self):
        with tempfile.TemporaryDirectory() as directory:
            document = Path(directory) / "giga-layers.capy"
            document.write_bytes(b"x" * 1024)
            need = 2 * 1024 + 10 * (1 << 30)
            bench.check_free_disk("tcl", need, [document], GIGAPIXEL, copies=2)
            with self.assertRaisesRegex(SystemExit, "tcl has 10.0 GiB free but this chain needs 10.0 GiB"):
                bench.check_free_disk("tcl", need - 1, [document], GIGAPIXEL, copies=2)


class VersionTest(unittest.TestCase):
    def test_tag_keeps_its_name_and_ref_uses_short_commit(self):
        self.assertEqual(bench_builds.label("v1.0.15", "1" * 40, True), "v1.0.15")
        self.assertEqual(bench_builds.label("origin/main", "5a0ba630621130e9f6fb3baeea83bca9c6a815b6", False), "g5a0ba6306")

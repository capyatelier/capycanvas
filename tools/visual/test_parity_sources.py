import hashlib
import json
import tempfile
import unittest
from pathlib import Path

import parity
from parity_sources import CaptureSources, source_seal
from test_parity import write_synthetic_capture_cell


class CaptureComposition(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name)
        self.sources = []
        for index, suffix in enumerate(("original", "repair")):
            root = self.path / suffix
            root.mkdir()
            run_id = f"run-20261205T0{index + 1}0000Z-a"
            run = dict(run_id=run_id, hosts=["gtk", "gpu"], themes=["light"], states=["default"], fixture="none",
                       size=[1280, 800], scale=1, reduced_motion=True, utc_offset_minutes=0)
            if not index:
                run["capture_errors"] = [{"host": "gpu", "theme": "light", "error": "paint/layers: native recorder stopped"}]
            (root / "run.json").write_text(json.dumps(run))
            exe = root / "binary"
            exe.write_bytes(suffix.encode())
            binary_hash = hashlib.sha256(exe.read_bytes()).hexdigest()
            binary = dict(test=str(exe), test_sha256=binary_hash, helper=str(exe), helper_sha256=binary_hash)
            frozen = root / "frozen.json"
            frozen.write_text(json.dumps({"source_tree": "a"*40, "hosts": dict(gtk=binary, gpu=binary)}))
            command = root / "command.json"
            command.write_text(json.dumps(["parity.py", "--gtk-exe", str(exe), "--gpu-exe", str(exe), "--out", str(root)]))
            for host in run["hosts"]:
                write_synthetic_capture_cell(root, host, "light", "default", run_id=run_id)
                session = root / "session" / f"{host}-light-paint-layers"
                session.mkdir(parents=True)
                for name in ("config/gtk-4.0/settings.ini", "fontconfig/fonts.conf"):
                    config = session / name
                    config.parent.mkdir(parents=True)
                    config.write_text(name)
                (session / "run.log").write_text("test native_parity_capture ... ok\ntest result: ok. 1 passed; 0 failed;\n")
            self.sources.append(dict(root=str(root), frozen=str(frozen), command=str(command), seal=source_seal(root, frozen, command),
                                     themes=["light"], states=["default"], reason="native capture repair"))
        self.original = self.path / "original"
        self.repair = self.path / "repair"
        self.descriptor = self.path / "sources.json"
        self.output = self.path / "out"

    def select(self):
        self.descriptor.write_text(json.dumps(self.sources))
        return CaptureSources(self.descriptor, self.original, self.output, parity.expected_capture_states)

    def compare(self):
        self.select()
        return parity.compare_directory(self.original, out_dir=self.output, capture_sources=self.descriptor,
                                        themes=["light"], states=["default"])

    def reseal(self):
        record = self.sources[1]
        record["seal"] = source_seal(self.repair, record["frozen"], record["command"])

    def test_pair_reads_repaired_native_run_and_keeps_original_failure(self):
        report = self.compare()
        self.assertTrue(report["acquisition"]["complete"], report["acquisition"]["issues"])
        self.assertEqual({row["run_id"] for row in report["acquisition"]["cell_sources"]}, {self.sources[1]["seal"]["run_id"]})
        self.assertEqual(len(report["acquisition"]["replaced_originals"]), 2)
        self.assertTrue(report["acquisition"]["sources"][0]["capture_errors"])
        self.assertEqual(Path(report["pairs"][0]["gtk_png"]).parent, self.repair / "gtk/light")

    def test_missing_cell_and_failed_native_process_cannot_fall_back_to_original(self):
        (self.repair / "gpu/light/default.png").unlink()
        log = self.repair / "session/gtk-light-paint-layers/run.log"
        log.write_text(log.read_text() + "test result: FAILED. 0 passed; 1 failed;\n")
        self.reseal()
        a = self.compare()["acquisition"]
        self.assertFalse(a["complete"])
        self.assertTrue(any("native_arm_inputs_missing_changed_or_process_failed" in i for i in a["issues"]))
        self.assertTrue(any("missing_png" in i for i in a["issues"]))

    def test_conflicting_foreign_older_and_changed_sources_are_rejected(self):
        for change, expected in (("conflict", "duplicate source"), ("product", "foreign product"),
                                 ("input", "foreign capture inputs"), ("older", "older than original"), ("changed", "changed")):
            with self.subTest(change=change):
                saved = [dict(item) for item in self.sources]
                run_path = self.repair / "run.json"
                frozen_path = self.repair / "frozen.json"
                old_run, old_frozen = run_path.read_bytes(), frozen_path.read_bytes()
                if change == "conflict":
                    self.sources.append(dict(self.sources[1]))
                elif change == "product":
                    build = json.loads(old_frozen)
                    build["source_tree"] = "b"*40
                    frozen_path.write_text(json.dumps(build))
                    self.reseal()
                elif change == "input":
                    run = json.loads(old_run)
                    run["reduced_motion"] = False
                    run_path.write_text(json.dumps(run))
                    self.reseal()
                elif change == "older":
                    self.sources.reverse()
                else:
                    run_path.write_bytes(old_run + b"\n")
                if change == "older":
                    self.descriptor.write_text(json.dumps(self.sources))
                    with self.assertRaisesRegex(ValueError, expected):
                        CaptureSources(self.descriptor, self.repair, self.output, parity.expected_capture_states)
                else:
                    with self.assertRaisesRegex(ValueError, expected):
                        self.select()
                self.sources = saved
                run_path.write_bytes(old_run)
                frozen_path.write_bytes(old_frozen)

    def test_foreign_executable_and_native_input_changes_are_not_accepted(self):
        command = self.repair / "command.json"
        original = command.read_bytes()
        args = json.loads(original)
        args[args.index("--gpu-exe") + 1] = str(self.original / "binary")
        command.write_text(json.dumps(args))
        with self.assertRaisesRegex(ValueError, "different gpu executable"):
            self.reseal()
        command.write_bytes(original)
        (self.repair / "session/gtk-light-paint-layers/fontconfig/fonts.conf").write_text("different font source")
        self.reseal()
        self.assertFalse(self.compare()["acquisition"]["complete"])

    def test_foreign_row_and_multiple_rows_for_one_cell_are_rejected(self):
        path = self.repair / "gtk/light/manifest.jsonl"
        row = json.loads(path.read_text())
        path.write_text(json.dumps(row) + "\n" + json.dumps(row) + "\n")
        with self.assertRaisesRegex(ValueError, "conflicting entries"):
            self.reseal()
        row["run_id"] = self.sources[0]["seal"]["run_id"]
        path.write_text(json.dumps(row))
        with self.assertRaisesRegex(ValueError, "foreign capture row"):
            self.reseal()

    def test_unrelated_photo_failure_does_not_block_selected_workspace_pair(self):
        run_path = self.original / "run.json"
        run = json.loads(run_path.read_text())
        run["capture_errors"][0]["error"] = "photo/workspaces: native recorder stopped"
        run_path.write_text(json.dumps(run))
        for host in run["hosts"]:
            for state in ("paint-default", "sketch-default"):
                directory = self.original / host / "light"
                row = write_synthetic_capture_cell(self.original, host, "light", state, run_id=run["run_id"], append_manifest=False)
                workspace = parity.state_spec(state).workspace
                row.update(presented_workspace_id=row["workspace_id"], visible_tabs=[*parity.REQUIRED_TABS[workspace], "custom-toolbar-9"])
                (directory / f"{state}.meta.json").write_text(json.dumps(row))
                (directory / f"{state}.inventory.json").write_text(json.dumps({"panels": {"CustomToolbar(9)": {"rect": [0, 0, 10, 10]}}}))
                with (directory / "manifest.jsonl").open("a") as manifest:
                    manifest.write(json.dumps(row) + "\n")
        def acquisition(states):
            return parity.compare_directory(self.original, self.output, themes=["light"], states=states)["acquisition"]
        selected = acquisition(["paint-default", "sketch-default"])
        self.assertTrue(selected["complete"], selected["issues"])
        self.assertTrue(selected["source_capture_errors"])
        missing = acquisition(["photo-default"])
        self.assertFalse(missing["complete"])
        self.assertTrue(any("native recorder stopped" in i for i in missing["issues"]))

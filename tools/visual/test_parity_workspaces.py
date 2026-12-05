import hashlib
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from PIL import Image
import parity


class WorkspaceCaptures(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.base = Path(self.scratch.name)

    def record(self, host, name, **fields):
        spec = parity.state_spec(name)
        directory = self.base / host / "light"
        directory.mkdir(parents=True, exist_ok=True)
        row = dict(host=host, theme="light", state=name, workspace_id=parity.WORKSPACE_IDS[spec.workspace],
                   run_id="current", status="captured", scale=1, logical_size=[20, 20], fixture="none", a11y_ok=True)
        row["presented_workspace_id"] = row["workspace_id"]
        row.update(fields)
        panels = {"CustomToolbar(9)": {"rect": [0, 0, 10, 10]}, "Color": {"rect": [1, 1, 10, 10]}}
        (directory / f"{name}.inventory.json").write_text(json.dumps({"panels": panels}))
        with (directory / "manifest.jsonl").open("a") as manifest:
            manifest.write(json.dumps(row) + "\n")
        (directory / f"{name}.meta.json").write_text(json.dumps(row))
        (directory / f"{name}.a11y.json").write_text(json.dumps({"found": True, "nodes": [{"role": "frame"}]}))
        Image.new("RGB", (20, 20)).save(directory / f"{name}.png")

    def inspect(self, name, host="gpu"):
        return parity.inspect_expected_cell(self.base, host, "light", name, expected_run_id="current")

    def test_long_output_runs_and_cleans_up_in_explicit_short_tmpdir(self):
        session = self.base / ("long-home-output-" * 3) / "session" / "gtk-light"
        with tempfile.TemporaryDirectory(dir="/var/tmp", prefix="px") as short_tmp:
            def capture(cmd, *, env, **kwargs):
                runtime = Path(env["TMPDIR"])
                self.assertEqual(runtime.parent, Path(short_tmp))
                self.assertLessEqual(len(os.fsencode(runtime)), 44)
                self.assertEqual(runtime.stat().st_mode & 0o777, 0o700)
                (runtime / "private-file").touch()
                return parity.subprocess.CompletedProcess(cmd, 0)

            with patch.dict(os.environ, TMPDIR=short_tmp), patch.object(parity, "build_isolated_env", return_value={}), \
                    patch.object(parity.subprocess, "run", side_effect=capture), patch.object(parity, "cleanup_private_brokers") as clean:
                parity._capture_arm("gtk", "light", 320, 200, 1, [parity.state_spec("paint-default")], None,
                                    session.parent, session, self.base, self.base, None, False, 1000, "run-test", True)
            clean.assert_called_once()
            self.assertEqual(list(Path(short_tmp).iterdir()), [])

    def test_short_socket_scratch_falls_back_for_unusable_long_and_system_tmp(self):
        with tempfile.TemporaryDirectory(dir="/var/tmp", prefix="px") as scratch:
            base = Path(scratch)
            unusable = base / "file"
            unusable.touch()
            long = base / ("é" * 17)
            long.mkdir()
            with patch.object(parity, "CAPTURE_TMP_FALLBACK", base):
                for requested in (str(unusable), str(long), "/tmp", ""):
                    with self.subTest(requested=requested), patch.dict(os.environ, TMPDIR=requested):
                        tmp = parity._short_capture_tmp(base / ("long" * 12), "p-gl-")
                        self.assertEqual(tmp.parent, base)
                        self.assertLessEqual(len(os.fsencode(tmp)), 44)
                        tmp.rmdir()
                        self.assertIsNone(parity._short_capture_tmp(base / "tmp", "p-gl-"))

    def test_full_acquisition_uses_fresh_workspaces_and_keeps_the_in_scope_journeys(self):
        states = parity.resolve_states(parity.FULL_STATES)
        with patch.object(parity, "_capture_arm") as launch:
            parity.run_host_capture("gtk", "light", 1440, 900, 1, states, None, self.base, Path("/capture"))
        arms = {call.args[8].name: [spec.name for spec in call.args[5]] for call in launch.call_args_list}
        for workspace in parity.WORKSPACE_IDS:
            self.assertEqual(arms[f"gtk-light-{workspace}-workspaces"], [f"{workspace}-default", f"{workspace}-panels"])
        for group in ("layers", "p3", "p4", "p5", "p6"):
            self.assertEqual(set(arms[f"gtk-light-paint-{group}"]), set(parity.STATE_GROUPS[group]) - {"close-confirm-dialog"})
        self.assertNotIn("close-confirm-dialog", parity.FULL_STATES)
        self.assertIn("close-confirm-dialog", parity.STATE_GROUPS["p3"])
        self.assertEqual(parity.state_spec("collapsed-columns").setup, "collapse-open:rail:Layers")
        self.assertEqual(parity.state_spec("drawer").setup.split("|"), ["collapse-open:rail:Layers", "enable-drawer:rail-empty:Layers"])

        self.assertEqual([c.kwargs["native_test"] for c in launch.call_args_list if "native_test" in c.kwargs],
                         ["native_parity_font_reference"])

    def test_font_binding_survives_recorded_arm_failure_and_rejects_changed_capture_inputs(self):
        manifest = self.base / "run.json"
        source = {"run_id": "r", "size": [1440, 900], "scale": 1, "states": ["default"]}
        def save(value):
            manifest.write_text(json.dumps(value, indent=2) + "\n")
        save(source)
        original = parity.reference_binding(self.base)
        terminal = dict(source, capture_errors=[{"host": "gpu", "theme": "light", "error": "capture failed"}])
        save(terminal)
        self.assertEqual(parity.reference_binding(self.base), original)
        self.assertEqual(json.loads(manifest.read_bytes()), terminal)
        for change in ({"size": [1280, 900]}, {"scale": 2}, {"states": ["hovered"]}, {"run_id": "new"}):
            save(dict(terminal, **change))
            self.assertNotEqual(parity.reference_binding(self.base), original)

    def test_external_reference_requires_original_run_font_and_render_environment(self):
        corpus = self.base / "corpus"
        refs = self.base / "references"
        corpus.mkdir()
        refs.mkdir()
        (corpus / "run.json").write_text(json.dumps({"run_id": "r1", "scale": 1}))
        (refs / "source.json").write_text(json.dumps(parity.reference_binding(corpus)))
        for host in ("gtk", "gpu"):
            parity.prepare_session_files(corpus / "session" / f"{host}-light-original", "light")
            parity.prepare_session_files(refs / "session" / f"{host}-light-font", "light")
            path = corpus / host / "light"
            path.mkdir(parents=True)
            (path / "font-calibration.png").write_bytes(b"source png")
            (path / "font-calibration.json").write_text(json.dumps({
                "host": host, "theme": "light", "scale": 1, "run_id": "r1",
                "png_sha256": hashlib.sha256(b"source png").hexdigest(), "samples": [{"font_sha256": "a"*64}]}))
        controls = {"match": dict(gtk_sha256="a"*64, gpu_sha256="a"*64, status="measured"),
                    "alternate": dict(gtk_sha256="a"*64, gpu_sha256="b"*64, status="measured")}
        with patch.object(parity, "load_font_calibration", return_value=controls):
            def read():
                return parity.read_bound_controls(corpus, refs, "light", 1, "r1")
            measured = read()
            self.assertEqual(measured["match"]["status"], "measured")
            self.assertEqual(measured["alternate"]["status"], "unsupported")
            settings = refs / "session/gtk-light-font/config/gtk-4.0/settings.ini"
            settings.write_text("changed hinting")
            with self.assertRaisesRegex(ValueError, "font environment"):
                read()
            (corpus / "run.json").write_text(json.dumps({"run_id": "another"}))
            with self.assertRaisesRegex(ValueError, "different capture"):
                read()

    def test_failed_arm_keeps_the_other_native_workspaces_in_the_acquisition(self):
        selected = parity.resolve_states("paint-default,sketch-default,photo-default")
        with patch.object(parity, "_capture_arm", side_effect=[RuntimeError("fixture failed"), None, None]) as launch:
            with self.assertRaisesRegex(RuntimeError, "paint/workspaces: fixture failed"):
                parity.run_host_capture("gpu", "dark", 1440, 900, 1, selected, None, self.base, Path("/capture"))
        self.assertEqual([call.args[5][0].workspace for call in launch.call_args_list], ["paint", "sketch", "photo"])

    def test_selected_panel_passes_only_the_requested_workspace_and_state_to_the_fixture(self):
        selected = parity.resolve_states("photo-panel-histogram")
        env = parity.build_isolated_env("gpu", "dark", 1440, 900, 1, selected, None, self.base, self.base, Path("/capture"))
        self.assertEqual((env["CAPY_PARITY_WORKSPACE"], env["CAPY_PARITY_STATES"]), ("photo", "photo-panel-histogram"))
        self.assertEqual(env["CAPY_PARITY_JOURNEYS"], "")
        self.assertEqual(parity.expected_capture_states(self.base, ["gpu"], ["dark"], ["photo-panel-histogram"]),
                         ["photo-panel-histogram"])
        self.assertEqual([s.name for s in parity.resolve_states("sketch-panels")], ["sketch-default", "sketch-panels"])

    def test_all_tabs_uses_both_observed_defaults_and_preserves_unmatched_panels(self):
        base = list(parity.REQUIRED_TABS["photo"])
        self.record("gtk", "photo-default", visible_tabs=base + ["custom-toolbar-37"])
        self.record("gpu", "photo-default", visible_tabs=base)
        names = parity.expected_capture_states(self.base, ["gtk", "gpu"], ["light"], ["photo-panels"])
        self.assertEqual(set(names), {"photo-default"} | {f"photo-panel-{p}" for p in base + ["custom-toolbar-37"]})
        self.record("gpu", "photo-panel-custom-toolbar-37", active_panel="custom-toolbar-37", target_rect=[0, 0, 10, 10])
        self.assertIn("panel_missing_from_workspace_default", self.inspect("photo-panel-custom-toolbar-37")["reasons"])
        (self.base / "run.json").write_text(json.dumps({"run_id": "next"}))
        names = parity.expected_capture_states(self.base, ["gtk", "gpu"], ["light"], ["photo-panels"])
        self.assertNotIn("photo-panel-custom-toolbar-37", names)

    def test_workspace_and_active_panel_must_be_observed_in_the_native_receipt(self):
        self.record("gpu", "sketch-default", visible_tabs=["custom-toolbar-9"])
        self.assertTrue(self.inspect("sketch-default")["valid"])
        self.record("gpu", "sketch-default", visible_tabs=["custom-toolbar-9"], workspace_id=parity.WORKSPACE_IDS["paint"])
        self.assertIn("workspace_identity_mismatch", self.inspect("sketch-default")["reasons"])
        self.record("gpu", "sketch-default", visible_tabs=["custom-toolbar-9"], presented_workspace_id=parity.WORKSPACE_IDS["photo"])
        self.assertIn("presented_workspace_mismatch", self.inspect("sketch-default")["reasons"])
        self.record("gpu", "sketch-default", visible_tabs=[])
        self.assertIn("workspace_tabs_unavailable", self.inspect("sketch-default")["reasons"])
        self.record("gpu", "photo-default", visible_tabs=["layers"])
        self.assertIn("workspace_tabs_incomplete", self.inspect("photo-default")["reasons"])
        self.record("gpu", "paint-panel-color", active_panel="properties", target_rect=[1, 1, 10, 10])
        self.assertIn("active_panel_mismatch", self.inspect("paint-panel-color")["reasons"])
        self.record("gpu", "paint-panel-color", active_panel="color", target_rect=[30, 30, 10, 10])
        self.assertIn("panel_body_missing", self.inspect("paint-panel-color")["reasons"])
        self.record("gpu", "paint-panel-color", active_panel="color", target_rect=[1, 1, 10, 10])
        self.assertTrue(self.inspect("paint-panel-color")["valid"])
        self.record("gpu", "paint-panel-color", active_panel="color", target_rect=[2, 2, 10, 10])
        self.assertIn("panel_inventory_mismatch", self.inspect("paint-panel-color")["reasons"])
        path = self.base / "gpu/light/paint-panel-color.meta.json"
        data = json.loads(path.read_text())
        path.write_text(json.dumps(dict(data, active_panel="layers")))
        self.assertIn("sidecar_active_panel_mismatch", self.inspect("paint-panel-color")["reasons"])

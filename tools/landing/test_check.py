import contextlib
import io
import json
import os
from pathlib import Path
import shlex
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import check


def metadata(root, *packages):
    entries = [{"name": name, "id": f"path+file://{root}/{directory}#{name}@1.2.0",
                "manifest_path": f"{root}/{directory}/Cargo.toml",
                "dependencies": [{"name": dependency, "kind": kind} for dependency, kind in dependencies]}
               for name, directory, dependencies in packages]
    return {"workspace_root": str(root), "target_directory": f"{root}/target", "packages": entries,
            "workspace_members": [entry["id"] for entry in entries]}


WORKSPACE = check.Workspace(metadata(
    "/work/capy",
    ("ctk", "crates/ctk", []),
    ("ctk-runtime", "crates/ctk-runtime", [("ctk", None), ("serde", None)]),
    ("layer-ui-app", "crates/layer-ui-app", [("ctk-runtime", None)]),
    ("layer-ui-owner", "crates/layer-ui-owner", [("layer-ui-app", "dev")]),
    ("layer-core", "crates/layer-core", []),
    ("layer-linux-gpu", "apps/layer-linux-gpu", [("layer-core", None), ("ctk", "build")]),
))


def artifact(name, kinds, test, executable):
    return json.dumps({"reason": "compiler-artifact", "manifest_path": "/work/capy/crates/ctk/Cargo.toml",
                       "target": {"name": name, "kind": kinds}, "profile": {"test": test},
                       "executable": executable})


class WorkspaceTest(unittest.TestCase):
    def test_a_file_belongs_to_the_deepest_package_directory(self):
        self.assertEqual(WORKSPACE.owner("crates/ctk-runtime/src/lib.rs"), "ctk-runtime")
        self.assertEqual(WORKSPACE.owner("crates/ctk/tests/pattern_guards.rs"), "ctk")
        self.assertIsNone(WORKSPACE.owner("crates/ctk-wayland/src/lib.rs"))

    def test_docs_and_scripts_touch_no_package(self):
        self.assertEqual(WORKSPACE.touched(["docs/COMMIT_GUIDE.md", "tools/landing/check.py", "AGENTS.md"]), set())

    def test_shared_build_inputs_touch_every_package(self):
        for path in ("Cargo.lock", "Cargo.toml", ".cargo/config.toml", "vendor/wgpu-core/src/lib.rs",
                     "assets/locales/en/main.ftl", "tools/validation/layering.rs"):
            with self.subTest(path=path):
                self.assertEqual(WORKSPACE.touched([path]), set(WORKSPACE.dirs))

    def test_affected_packages_include_every_dependent_kind(self):
        self.assertEqual(WORKSPACE.affected(["crates/ctk/src/lib.rs"]),
                         {"ctk", "ctk-runtime", "layer-ui-app", "layer-ui-owner", "layer-linux-gpu"})
        self.assertEqual(WORKSPACE.affected(["crates/layer-ui-owner/src/owner.rs"]), {"layer-ui-owner"})

    def test_landing_rechecks_only_packages_both_sides_reach(self):
        arrived = ["crates/ctk/src/lib.rs"]
        self.assertEqual(WORKSPACE.shared(arrived, ["crates/layer-ui-app/src/phone.rs"]),
                         {"layer-ui-app", "layer-ui-owner"})
        self.assertEqual(WORKSPACE.shared(arrived, ["crates/layer-core/src/lib.rs"]), {"layer-linux-gpu"})
        self.assertEqual(WORKSPACE.shared([], ["crates/layer-core/src/lib.rs"]), set())

    def test_hosts_run_their_own_suites_and_leave_gpu_suites_to_be_named(self):
        affected = {"ctk", "ctk-wayland", "layer-host", "layer-render-wgpu", "layer-linux-gpu"}
        with contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(check.narrowed(affected, "Linux"), ["ctk", "ctk-wayland"])
            self.assertEqual(check.narrowed(affected, "Darwin"), ["ctk"])
        self.assertIn("not run here: layer-host, layer-linux-gpu, layer-render-wgpu", output.getvalue())
        self.assertNotIn("layer-render-wgpu", check.runnable("Darwin"))
        self.assertNotIn("layer-ui-driver", check.runnable("Linux"))

    def test_untracked_files_only_matter_inside_the_build(self):
        status = [" M docs/testing.md", "?? notes.local.md", "?? apps/layer-web/", "?? crates/ctk/src/new.rs",
                  "?? tools/validation/extra.rs"]
        self.assertEqual(check.dirt(status, WORKSPACE),
                         [" M docs/testing.md", "?? crates/ctk/src/new.rs", "?? tools/validation/extra.rs"])


class CargoOutputTest(unittest.TestCase):
    def test_only_test_profile_executables_are_run(self):
        lines = [
            "   Compiling ctk v1.2.0",
            json.dumps({"reason": "compiler-message", "message": {"rendered": "warning"}}),
            artifact("ctk", ["lib"], False, None),
            artifact("build-script-build", ["custom-build"], False, "/t/build/ctk/build-script-build"),
            artifact("ctk", ["lib"], True, "/t/debug/deps/ctk-1"),
            artifact("pattern_guards", ["test"], True, "/t/debug/deps/pattern_guards-2"),
            json.dumps({"reason": "build-finished", "success": True}),
        ]
        self.assertEqual(check.test_binaries("ctk", lines), [
            check.Binary("ctk", "lib ctk", "/t/debug/deps/ctk-1", "/work/capy/crates/ctk"),
            check.Binary("ctk", "test pattern_guards", "/t/debug/deps/pattern_guards-2", "/work/capy/crates/ctk"),
        ])

    def test_tally_counts_passes_and_names_failures(self):
        log = "\n".join([
            "running 3 tests",
            "test a::passes ... ok",
            "test a::fails ... FAILED",
            "test src/dispatch.rs - dispatch::Keys (line 109) - compile fail ... FAILED",
            "test a::slow has been running for over 60 seconds",
            "test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s",
            "test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s",
        ])
        self.assertEqual(check.tally(log, 101, "lib ctk"),
                         (5, ["a::fails", "src/dispatch.rs - dispatch::Keys (line 109) - compile fail"]))
        self.assertEqual(check.tally("test result: ok. 2 passed; 0 failed;", 0, "lib ctk"), (2, []))

    def test_a_crash_without_failed_tests_is_a_failure(self):
        self.assertEqual(check.tally("running 2 tests\ntest a ... ok\n", -11, "lib ctk"),
                         (0, ["lib ctk exited abnormally"]))
        self.assertEqual(check.tally("test result: ok. 2 passed; 0 failed;", 134, "doc"), (2, ["doc exited abnormally"]))

    def test_doc_tests_are_found_from_fenced_doc_comments(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory, "src/nested")
            source.mkdir(parents=True)
            (source / "lib.rs").write_text("/// Keys.\n///\n/// ```text\n/// a\n/// ```\npub struct Keys;\n")
            self.assertTrue(check.has_doc_tests(directory))
            (source / "lib.rs").write_text("// ```\npub struct Keys;\n")
            self.assertFalse(check.has_doc_tests(directory))


class BudgetTest(unittest.TestCase):
    def test_threads_share_the_cores_within_the_configured_cap(self):
        self.assertEqual(check.thread_budget(192, 20, 4), 4)
        self.assertEqual(check.thread_budget(16, 4, 8), 4)
        self.assertEqual(check.thread_budget(12, 25, 4), 1)
        self.assertEqual(check.thread_budget(8, 0, 4), 4)

    def test_only_suites_on_the_software_adapter_lift_the_cargo_config_cap(self):
        self.assertEqual(check.thread_cap(False, True, 4), check.SOFTWARE_THREAD_CAP)
        self.assertEqual(check.thread_cap(True, True, 4), 4)
        self.assertEqual(check.thread_cap(False, False, 4), 4)
        self.assertEqual(check.thread_budget(192, 2, check.thread_cap(False, True, 4)), 24)
        self.assertEqual(check.thread_budget(192, 20, check.thread_cap(False, True, 4)), 9)

    def test_cargo_config_environment_follows_cargo_precedence(self):
        config = 'other = "x"\n[env]\nRUST_TEST_THREADS = "4"\nFORCED = { value = "1", force = true }\nKEPT = "config"\n'
        self.assertEqual(check.cargo_environment(config, {"KEPT": "caller", "FORCED": "0"}),
                         {"RUST_TEST_THREADS": "4", "FORCED": "1"})
        self.assertEqual(check.cargo_environment("", {}), {})

    def test_baseline_failures_are_known_and_others_are_new(self):
        results = {"layer-render-wgpu": {"failures": ["a", "b"]}, "ctk": {"failures": ["a"]},
                   "layer-ui": {"failures": []}}
        self.assertEqual(check.separate(results, {"layer-render-wgpu": ["b", "c"]}),
                         {"layer-render-wgpu": (["a"], ["b"]), "ctk": (["a"], []), "layer-ui": ([], [])})


class AdapterTest(unittest.TestCase):
    def test_suites_render_on_lavapipe_unless_the_caller_chose_a_driver(self):
        with tempfile.NamedTemporaryFile() as icd:
            lavapipe = {"VK_DRIVER_FILES": icd.name, "VK_ICD_FILENAMES": icd.name}
            self.assertEqual(check.software_adapter("Linux", {}, icd.name), lavapipe)
            self.assertEqual(check.software_adapter("Linux", {"CAPY_GPU_ALLOW_DISPLAY": "0"}, icd.name), lavapipe)
            for environ in ({"CAPY_GPU_ALLOW_DISPLAY": "1"}, {"VK_ICD_FILENAMES": "/x.json"}, {"VK_DRIVER_FILES": "/x"}):
                with self.subTest(environ=environ):
                    self.assertEqual(check.software_adapter("Linux", environ, icd.name), {})
            self.assertEqual(check.software_adapter("Darwin", {}, icd.name), {})
        self.assertEqual(check.software_adapter("Linux", {}, "/no/such/lvp_icd.json"), {})

    def test_linux_runs_gpu_suites_only_under_a_gpu_lock_or_with_the_display_allowed(self):
        self.assertFalse(check.gpu_suites_allowed("Linux", {}))
        self.assertTrue(check.gpu_suites_allowed("Linux", {"CAPY_GPU_LOCKED": "41:00.0"}))
        self.assertTrue(check.gpu_suites_allowed("Linux", {"CAPY_GPU_ALLOW_DISPLAY": "1"}))
        self.assertTrue(check.gpu_suites_allowed("Darwin", {}))

    def test_named_gpu_suites_are_skipped_without_a_gpu_lock(self):
        with tempfile.TemporaryDirectory() as directory, \
                patch.dict(os.environ, {"PATH": os.environ["PATH"]}, clear=True), \
                patch.object(check.platform, "system", return_value="Linux"), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            gate = check.Gate(Path(directory), check.Workspace(metadata(directory)), "0" * 40)
            self.assertEqual(gate.admitted(["layer-ui-driver", "ctk", "layer-render-wgpu"]), ["ctk"])
            self.assertEqual(gate.checks, {"layer-ui-driver": "skipped", "layer-render-wgpu": "skipped"})
            self.assertEqual(gate.environment("layer-ui-driver"), gate.env)
        self.assertIn("skip layer-ui-driver: GPU suite", output.getvalue())


class GitTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.repo = Path(temporary.name)
        self.env = dict(os.environ, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull)
        self.git("init", "--initial-branch=main")
        self.git("config", "user.name", "Landing Test")
        self.git("config", "user.email", "landing@example.com")
        Path(self.repo, "crates/ctk/src").mkdir(parents=True)
        Path(self.repo, "crates/ctk/src/lib.rs").write_text("pub fn ctk() {}\n")
        self.git("add", ".")
        self.git("commit", "-m", "First")
        self.sha = self.git("rev-parse", "HEAD")
        self.workspace = check.Workspace(metadata(self.repo, ("ctk", "crates/ctk", [])))

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.repo, env=self.env, check=True, capture_output=True,
                              text=True).stdout.strip()

    def test_short_full_and_branch_refs_resolve_to_the_full_commit(self):
        for ref in (self.sha[:7], self.sha, "main", "HEAD"):
            with self.subTest(ref=ref):
                self.assertEqual(check.resolve(self.repo, ref), self.sha)
        with self.assertRaisesRegex(SystemExit, "does not name a commit"):
            check.resolve(self.repo, "no-such-branch")

    def test_the_tree_must_stay_at_the_commit_without_build_changes(self):
        self.assertIsNone(check.unpinned(self.repo, self.workspace, self.sha))
        Path(self.repo, "notes.local.md").write_text("notes\n")
        self.assertIsNone(check.unpinned(self.repo, self.workspace, self.sha))
        Path(self.repo, "crates/ctk/src/extra.rs").write_text("\n")
        self.assertIn("crates/ctk/src/extra.rs", check.unpinned(self.repo, self.workspace, self.sha))
        Path(self.repo, "crates/ctk/src/extra.rs").unlink()
        Path(self.repo, "crates/ctk/src/lib.rs").write_text("pub fn changed() {}\n")
        self.assertIn("lib.rs", check.unpinned(self.repo, self.workspace, self.sha))
        self.git("commit", "-am", "Second")
        self.assertIn(f"not {self.sha}", check.unpinned(self.repo, self.workspace, self.sha))

    def test_landing_keeps_the_checked_base_across_a_conflict(self):
        source = Path(self.repo, "crates/ctk/src/lib.rs")
        self.git("switch", "-c", "work")
        source.write_text("pub fn ours() {}\n")
        self.git("commit", "-am", "Ours")
        self.git("switch", "main")
        source.write_text("pub fn theirs() {}\n")
        self.git("commit", "-am", "Theirs")
        self.git("update-ref", "refs/remotes/origin/main", "main")
        self.git("switch", "work")

        def run(arguments):
            with contextlib.redirect_stdout(io.StringIO()) as output:
                status = check.main(arguments)
            return status, output.getvalue()

        with patch.dict(os.environ, self.env), patch.object(check, "fetch"), \
                patch.object(check.Workspace, "load", return_value=self.workspace), \
                patch.object(check, "Gate") as gate:
            status, output = run(["land", "--worktree", str(self.repo), "--branch", "work"])
            self.assertEqual(status, 1)
            gate.assert_not_called()
            rerun = shlex.split(output.split("then run ")[1].splitlines()[0])
            self.assertEqual(rerun[:3], ["python3", "tools/landing/check.py", "land"])
            self.assertIn(self.sha, rerun)
            source.write_text("pub fn both() {}\n")
            self.git("add", ".")
            self.git("-c", "core.editor=true", "rebase", "--continue")
            status, output = run(rerun[2:])
            self.assertEqual(status, 0)
            self.assertIn("ready to push", output)
            gate.return_value.run.assert_called_once_with(["ctk"], [], True)


if __name__ == "__main__":
    unittest.main()

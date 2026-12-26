import base64
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
FLATPAK_DIR = ROOT / "packaging/flatpak"


class FlatpakBetaTests(unittest.TestCase):
    def test_flatpakref_stable_and_beta_outputs(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            key = root / "release-key.gpg"
            key.write_bytes(b"test-gpg-key-bytes")
            encoded = base64.b64encode(b"test-gpg-key-bytes").decode()

            stable_ref = root / "capycanvas.flatpakref"
            subprocess.run(
                [
                    sys.executable,
                    str(FLATPAK_DIR / "flatpakref.py"),
                    str(key),
                    "https://flatpak.capycanvas.art",
                    str(stable_ref),
                    "stable",
                    "Capy Canvas",
                    "capycanvas",
                ],
                check=True,
            )
            self.assertEqual(
                stable_ref.read_text(),
                "\n".join([
                    "[Flatpak Ref]",
                    "Name=art.capycanvas.CapyCanvas",
                    "Branch=stable",
                    "Title=Capy Canvas",
                    "IsRuntime=false",
                    "SuggestRemoteName=capycanvas",
                    "Url=https://flatpak.capycanvas.art",
                    "RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo",
                    f"GPGKey={encoded}",
                    "",
                ]),
            )

            beta_ref = root / "capycanvas-beta.flatpakref"
            subprocess.run(
                [
                    sys.executable,
                    str(FLATPAK_DIR / "flatpakref.py"),
                    str(key),
                    "https://flatpak-beta.capycanvas.art",
                    str(beta_ref),
                    "beta",
                    "Capy Canvas Beta",
                    "capycanvas-beta",
                ],
                check=True,
            )
            self.assertEqual(
                beta_ref.read_text(),
                "\n".join([
                    "[Flatpak Ref]",
                    "Name=art.capycanvas.CapyCanvas",
                    "Branch=beta",
                    "Title=Capy Canvas Beta",
                    "IsRuntime=false",
                    "SuggestRemoteName=capycanvas-beta",
                    "Url=https://flatpak-beta.capycanvas.art",
                    "RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo",
                    f"GPGKey={encoded}",
                    "",
                ]),
            )

            short = subprocess.run(
                [sys.executable, str(FLATPAK_DIR / "flatpakref.py"), str(key), "https://flatpak.capycanvas.art", str(stable_ref)],
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(short.returncode, 0)

    def test_publish_beta_deploys_before_pruning_and_writes_beta_headers(self):
        publish_work = ROOT / "target/flatpak-publish"
        existed = publish_work.exists()
        if not existed:
            self.addCleanup(lambda: shutil.rmtree(publish_work, ignore_errors=True))
        with tempfile.TemporaryDirectory() as work:
            tmp = Path(work)
            repo_src = tmp / "repository"
            (repo_src / "objects/ab").mkdir(parents=True)
            (repo_src / "summary").write_bytes(b"repo-summary")
            big_file = repo_src / "objects/ab/cd.file"
            with big_file.open("wb") as stream:
                stream.truncate(26 * 1024 * 1024)

            artifacts = tmp / "artifacts"
            artifacts.mkdir()
            tarball = artifacts / "capycanvas-1.2.0-beta.1-flatpak-repository.tar.zst"
            subprocess.run(["tar", "--zstd", "-cf", str(tarball), "-C", str(tmp), "repository"], check=True)

            log = tmp / "calls.jsonl"
            fake_bin = tmp / "bin"
            fake_bin.mkdir()
            for tool in ("npx", "node"):
                stub = fake_bin / tool
                stub.write_text(
                    f"#!{sys.executable}\n"
                    "import json, os, sys\n"
                    f"with open({str(log)!r}, 'a') as f: f.write(json.dumps([{tool!r}, *sys.argv[1:]]) + '\\n')\n"
                )
                stub.chmod(0o755)

            web_dir = tmp / "web"
            (web_dir / "site/scripts").mkdir(parents=True)
            (web_dir / "site/scripts/allow-downloads.mjs").write_text("")

            env = dict(os.environ)
            env["PATH"] = f"{fake_bin}{os.pathsep}{env['PATH']}"
            env["CAPYCANVAS_WEB"] = str(web_dir)

            result = subprocess.run(
                ["bash", str(FLATPAK_DIR / "publish.sh"), "--beta", str(artifacts)],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stderr)

            assets = publish_work / "assets"
            ref_text = (assets / "capycanvas-beta.flatpakref").read_text()
            self.assertIn("Branch=beta\n", ref_text)
            self.assertIn("Title=Capy Canvas Beta\n", ref_text)
            self.assertIn("SuggestRemoteName=capycanvas-beta\n", ref_text)
            self.assertIn("Url=https://flatpak-beta.capycanvas.art\n", ref_text)
            self.assertEqual(
                (assets / "_headers").read_text(),
                "/capycanvas-beta.flatpakref\n  Content-Type: application/vnd.flatpak.ref\n",
            )
            self.assertEqual(
                (assets / "_redirects").read_text(),
                "/objects/ab/cd.file https://downloads.capycanvas.art/flatpak-beta/objects/ab/cd.file 302\n",
            )
            self.assertFalse((assets / "objects/ab/cd.file").exists())

            calls = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertEqual(len(calls), 5, calls)
            self.assertEqual(calls[0][:5], ["npx", "--yes", "wrangler@4.160.0", "r2", "object"])
            self.assertIn("capycanvas-downloads/flatpak-beta/objects/ab/cd.file", calls[0])
            self.assertIn("packaging/flatpak/cloudflare/wrangler-beta.jsonc", calls[0])
            self.assertEqual(calls[1], ["node", str(web_dir / "site/scripts/allow-downloads.mjs")])
            self.assertEqual(calls[2], ["npx", "--yes", "wrangler@4.160.0", "deploy", "--config", "packaging/flatpak/cloudflare/wrangler-beta.jsonc"])
            self.assertEqual(calls[3], ["node", "tools/build/cloudflare_r2.mjs", "prune", "flatpak-beta/", "flatpak-beta/objects/ab/cd.file"])
            self.assertEqual(calls[4], ["node", str(web_dir / "site/scripts/allow-downloads.mjs")])

    def test_export_passes_beta_and_stable_flags_distinctly(self):
        dist_dir = ROOT / "dist/flatpak"
        dist_existed = dist_dir.exists()
        if not dist_existed:
            self.addCleanup(lambda: shutil.rmtree(dist_dir, ignore_errors=True))
        with tempfile.TemporaryDirectory() as work:
            tmp = Path(work)
            state = tmp / "state"
            (state / "app").mkdir(parents=True)
            (state / ".capy-flatpak-build").write_text("")
            (state / "app/metadata").write_text("[Application]\nname=art.capycanvas.CapyCanvas\n")
            (state / "repository").mkdir()
            (state / "repository/stale").write_text("old")

            log = tmp / "flatpak.jsonl"
            fake_bin = tmp / "bin"
            fake_bin.mkdir()
            stub = fake_bin / "flatpak"
            stub.write_text(
                f"#!{sys.executable}\n"
                "import json, sys\n"
                f"with open({str(log)!r}, 'a') as f: f.write(json.dumps(sys.argv[1:]) + '\\n')\n"
            )
            stub.chmod(0o755)

            base_env = dict(os.environ)
            base_env["PATH"] = f"{fake_bin}{os.pathsep}{base_env['PATH']}"
            base_env["CAPY_FLATPAK_BUILD_DIR"] = str(state)
            base_env.pop("SIGNED", None)
            base_env.pop("CAPY_FLATPAK_REPO_URL", None)

            stable_env = dict(base_env)
            stable_env.pop("CAPY_BETA_VERSION", None)
            res = subprocess.run(["bash", str(FLATPAK_DIR / "export.sh")], env=stable_env, capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, res.stderr)
            stable_calls = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertTrue((state / "repository/stale").exists())
            self.assertIn("--collection-id=art.capycanvas.Stable", stable_calls[0])
            self.assertEqual(stable_calls[0][-1], "stable")
            self.assertIn("--title=Capy Canvas", stable_calls[1])
            self.assertIn("--default-branch=stable", stable_calls[1])
            self.assertIn("--prune", stable_calls[1])
            self.assertIn("--prune-depth=2", stable_calls[1])
            self.assertTrue(stable_calls[2][-3].endswith("capycanvas-1.2.0-linux-x86_64.flatpak"))
            self.assertEqual(stable_calls[2][-1], "stable")

            log.unlink()
            beta_env = dict(base_env, CAPY_BETA_VERSION="1.2.0-beta.1")
            res = subprocess.run(["bash", str(FLATPAK_DIR / "export.sh")], env=beta_env, capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, res.stderr)
            beta_calls = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertFalse((state / "repository/stale").exists())
            self.assertIn("--collection-id=art.capycanvas.Beta", beta_calls[0])
            self.assertEqual(beta_calls[0][-1], "beta")
            self.assertIn("--title=Capy Canvas Beta", beta_calls[1])
            self.assertIn("--default-branch=beta", beta_calls[1])
            self.assertNotIn("--prune", beta_calls[1])
            self.assertNotIn("--prune-depth=2", beta_calls[1])
            self.assertTrue(beta_calls[2][-3].endswith("capycanvas-1.2.0-beta.1-linux-x86_64.flatpak"))
            self.assertEqual(beta_calls[2][-1], "beta")


if __name__ == "__main__":
    unittest.main()

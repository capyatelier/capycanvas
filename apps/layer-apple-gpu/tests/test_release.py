"""Exercise archive and upload boundaries without Xcode or signing services."""
import json
import os
import plistlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
FAKE_TOOLS = {
    "cargo": r"""
import json, os, sys
from pathlib import Path
if os.environ.get('CAPY_TEST_PUBLISH') == '1': sys.exit(1)
log = Path(os.environ['CAPY_TEST_CARGO_LOG'])
log.write_text(json.dumps({'arguments': sys.argv[1:], 'cwd': os.getcwd(),
    'environment': {key: os.environ[key] for key in ('MACOSX_DEPLOYMENT_TARGET', 'IPHONEOS_DEPLOYMENT_TARGET',
        'CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO', 'CARGO_PROFILE_RELEASE_STRIP') if key in os.environ}}))
status = int(os.environ.get('CAPY_TEST_CARGO_STATUS', '0'))
if status:
    print('fixture cargo diagnostic')
    sys.exit(status)
target = sys.argv[sys.argv.index('--target') + 1]
binary = Path(os.environ.get('CARGO_TARGET_DIR', 'target')) / target / 'release/layer-apple-gpu'
binary.parent.mkdir(parents=True, exist_ok=True)
binary.write_bytes(b'fixture executable')
dwarf = binary.parent / 'deps/layer_apple_gpu-0123.dSYM/Contents/Resources/DWARF/layer_apple_gpu-0123'
dwarf.parent.mkdir(parents=True, exist_ok=True)
dwarf.write_bytes(b'fixture debug information')
link = binary.parent / 'layer-apple-gpu.dSYM'
if not link.is_symlink(): link.symlink_to('deps/layer_apple_gpu-0123.dSYM', target_is_directory=True)
""",
    "codesign": r"""
import json, os, sys
from pathlib import Path
log = Path(os.environ['CAPY_TEST_CODESIGN_LOG'])
calls = json.loads(log.read_text()) if log.exists() else []
calls.append(sys.argv[1:]); log.write_text(json.dumps(calls))
""",
    "node": r"""
import json, os, sys
from pathlib import Path
if os.environ.get('CAPY_TEST_PUBLISH') == '1': sys.exit(1)
Path(os.environ['CAPY_TEST_NODE_LOG']).write_text(json.dumps(sys.argv[1:]))
""",
    "sw_vers": "print('25G83')\n",
    "xcrun": r"""
import json, plistlib, sys
from pathlib import Path
arguments = sys.argv[1:]
if arguments[:1] == ['actool']:
    catalog, value = Path(arguments[1]), lambda name: arguments[arguments.index(name) + 1]
    images = json.loads((catalog / 'AppIcon.appiconset/Contents.json').read_text())['images']
    if not images or not all((catalog / 'AppIcon.appiconset' / image['filename']).is_file() for image in images): sys.exit(9)
    platform = value('--platform')
    Path(value('--compile'), 'Assets.car').write_bytes(b'fixture catalog')
    icon = {'CFBundleIconFile': 'AppIcon', 'CFBundleIconName': 'AppIcon'} if platform == 'macosx' else \
        {'CFBundleIcons': {'CFBundlePrimaryIcon': {'CFBundleIconFiles': ['AppIcon60x60'], 'CFBundleIconName': 'AppIcon'}}}
    Path(value('--output-partial-info-plist')).write_bytes(plistlib.dumps(icon | {'FixtureActool': [platform, value('--minimum-deployment-target'), len(images)]}))
elif arguments[2:] == ['--show-sdk-version']:
    print('27.2')
elif arguments[2:] == ['--show-sdk-build-version']:
    print('24B8118')
elif arguments[2:3] == ['swift']:
    for path in arguments[5::2]: Path(path).write_bytes(b'fixture icon')
else:
    sys.exit(2)
""",
    "xcodebuild": r"""
import json, os, sys
from pathlib import Path
if sys.argv[1:] == ['-version']:
    print('Xcode 27.2\nBuild version 27B52')
    sys.exit(0)
Path(os.environ['CAPY_TEST_LOG']).write_text(json.dumps(sys.argv[1:]))
""",
    "ditto": r"""
import os, shutil, sys
from pathlib import Path
shutil.copytree(sys.argv[1], sys.argv[2], symlinks=True)
if 'CAPY_TEST_PAYLOAD_BYTES' in os.environ:
    resource = Path(sys.argv[2]) / 'Contents/Resources/large sparse asset.car'
    with resource.open('wb') as stream: stream.truncate(int(os.environ['CAPY_TEST_PAYLOAD_BYTES']))
    external = Path(sys.argv[2]).parent.parent / 'external files'
    external.mkdir()
    with (external / 'large asset').open('wb') as stream: stream.truncate(1073741824)
    (resource.parent / 'outside directory').symlink_to(external, target_is_directory=True)
    (resource.parent / 'outside file').symlink_to(external / 'large asset')
""",
    "hdiutil": r"""
import json, os, sys
from pathlib import Path
log = Path(os.environ['CAPY_TEST_DMG_LOG'])
calls = json.loads(log.read_text()) if log.exists() else []
calls.append(sys.argv[1:]); log.write_text(json.dumps(calls))
action = sys.argv[1]
if '-quiet' not in sys.argv: print('fixture DMG ' + action + ' diagnostic')
if action == 'create':
    if 'CAPY_TEST_PAYLOAD_BYTES' in os.environ:
        if '-size' not in sys.argv or '-fs' not in sys.argv: sys.exit(28)
        if sys.argv[sys.argv.index('-fs') + 1] != 'HFS+': sys.exit(28)
        capacity = sys.argv[sys.argv.index('-size') + 1]
        if not capacity.endswith('m'): sys.exit(28)
        if int(capacity[:-1]) * 1048576 < int(os.environ['CAPY_TEST_PAYLOAD_BYTES']) + 33554432: sys.exit(28)
    status = int(os.environ.get('CAPY_TEST_DMG_STATUS', '0'))
    if not status: Path(sys.argv[-1]).write_bytes(b'fixture DMG')
    sys.exit(status)
if action == 'verify': sys.exit(int(os.environ.get('CAPY_TEST_VERIFY_STATUS', '0')))
""",
}


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="capy release ")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        (self.root / "apps").symlink_to(ROOT / "apps", target_is_directory=True)
        (self.root / "Cargo.toml").write_text('[workspace.package]\nversion = "1.2.3"\n')
        self.script = self.root / "apps/layer-apple-gpu/release.sh"
        self.logs = {name: self.root / f"{name}.json" for name in ("xcode", "dmg", "cargo", "codesign", "node")}
        tools = self.root / "bin"
        tools.mkdir()
        for name, source in FAKE_TOOLS.items():
            path = tools / name
            path.write_text(f"#!{sys.executable}\n{source}")
            path.chmod(0o755)
        self.environment = {key: value for key, value in os.environ.items()
                            if not key.startswith("CAPY_APPLE_")
                            and key not in ("CARGO_TARGET_DIR", "MACOSX_DEPLOYMENT_TARGET", "IPHONEOS_DEPLOYMENT_TARGET", "CAPY_BETA_VERSION")}
        self.environment.update(PATH=str(tools) + os.pathsep + os.environ["PATH"],
                                CAPY_TEST_LOG=str(self.logs["xcode"]), CAPY_TEST_DMG_LOG=str(self.logs["dmg"]),
                                CAPY_TEST_CARGO_LOG=str(self.logs["cargo"]), CAPY_TEST_CODESIGN_LOG=str(self.logs["codesign"]),
                                CAPY_TEST_NODE_LOG=str(self.logs["node"]))

    def archive(self, platform):
        return self.root / f"dist/apple-{platform}/CapyCanvas.xcarchive"

    def log(self, name):
        return json.loads(self.logs[name].read_text())

    def run_release(self, *arguments, team=None):
        environment = dict(self.environment)
        if team:
            key = self.root / 'AuthKey.p8'
            key.touch()
            environment.update(CAPY_APPLE_TEAM=team, CAPY_APPLE_KEY=str(key),
                               CAPY_APPLE_KEY_ID='KEY', CAPY_APPLE_ISSUER='ISSUER')
        return subprocess.run(["bash", str(self.script), *arguments], env=environment, capture_output=True, text=True)

    def test_unsigned_ipad_archive_holds_the_released_bundle_and_cannot_upload(self):
        result = self.run_release("ipad")
        self.assertEqual(result.returncode, 0, result.stderr)
        cargo = self.log("cargo")
        self.assertEqual(cargo["arguments"], ["build", "--locked", "--release", "--features", "release-identity", "--target",
                                              "aarch64-apple-ios", "-p", "layer-apple-gpu", "--bin", "layer-apple-gpu"])
        self.assertEqual((Path(cargo["cwd"]), cargo["environment"]), (self.root, {"IPHONEOS_DEPLOYMENT_TARGET": "17.5",
                         "CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO": "packed", "CARGO_PROFILE_RELEASE_STRIP": "symbols"}))
        dsym = self.archive("ipad") / "dSYMs/Capy Canvas.app.dSYM"
        self.assertFalse(dsym.is_symlink())
        self.assertEqual((dsym / "Contents/Resources/DWARF/layer_apple_gpu-0123").read_bytes(), b"fixture debug information")
        app = self.archive("ipad") / "Products/Applications/Capy Canvas.app"
        info = plistlib.loads((app / "Info.plist").read_bytes())
        self.assertEqual((app / "layer-apple-gpu").read_bytes(), b"fixture executable")
        self.assertEqual({key: info[key] for key in ("CFBundleIdentifier", "CFBundleName", "CFBundleDisplayName", "CFBundleExecutable",
                                                     "CFBundleShortVersionString", "CFBundleVersion", "ITSAppUsesNonExemptEncryption",
                                                     "CFBundleSupportedPlatforms", "DTPlatformName", "DTSDKName", "DTXcode", "DTXcodeBuild",
                                                     "BuildMachineOSBuild", "MinimumOSVersion", "UIDeviceFamily", "UIRequiredDeviceCapabilities", "FixtureActool")},
                         {"CFBundleIdentifier": "art.capycanvas.CapyCanvas", "CFBundleName": "Capy Canvas",
                          "CFBundleDisplayName": "Capy Canvas", "CFBundleExecutable": "layer-apple-gpu",
                          "CFBundleShortVersionString": "1.2.3", "CFBundleVersion": "10203990",
                          "ITSAppUsesNonExemptEncryption": False, "CFBundleSupportedPlatforms": ["iPhoneOS"],
                          "DTPlatformName": "iphoneos", "DTSDKName": "iphoneos27.2", "DTXcode": "2720", "DTXcodeBuild": "27B52",
                          "BuildMachineOSBuild": "25G83", "MinimumOSVersion": "17.5", "UIDeviceFamily": [1, 2], "UIRequiredDeviceCapabilities": ["arm64"],
                          "FixtureActool": ["iphoneos", "17.5", 1]})
        self.assertEqual(info["CFBundleIcons"]["CFBundlePrimaryIcon"]["CFBundleIconName"], "AppIcon")
        self.assertNotIn("LSApplicationCategoryType", info)
        self.assertEqual((app / "Assets.car").read_bytes(), b"fixture catalog")
        self.assertEqual((app / "PrivacyInfo.xcprivacy").read_bytes(), (ROOT / "apps/layer-apple-gpu/PrivacyInfo.xcprivacy").read_bytes())
        self.assertIn('CFBundleDisplayName = "カピカン";', (app / "ja.lproj/InfoPlist.strings").read_text())
        self.assertEqual((app / "licenses/THIRD_PARTY_NOTICES.md").read_bytes(), (ROOT / "THIRD_PARTY_NOTICES.md").read_bytes())
        self.assertEqual(self.log("node")[1:], [str(self.root / "apps/layer-apple-gpu/Cargo.toml"), str(app / "packaged"), "aarch64-apple-ios"])
        archive = plistlib.loads((self.archive("ipad") / "Info.plist").read_bytes())
        self.assertEqual(archive["ApplicationProperties"], {"ApplicationPath": "Applications/Capy Canvas.app", "Architectures": ["arm64"],
                                                            "CFBundleIdentifier": "art.capycanvas.CapyCanvas",
                                                            "CFBundleShortVersionString": "1.2.3", "CFBundleVersion": "10203990"})
        self.assertEqual(self.log("codesign")[-2:], [["--force", "--sign", "-", str(app)], ["--verify", "--strict", "--verbose=2", str(app)]])
        self.assertFalse(self.logs["xcode"].exists())

    def test_a_test_build_holds_its_fonts(self):
        binary = self.root / "layer-apple-gpu"
        binary.write_bytes(b"fixture executable")
        app = self.root / "CapyGPU.app"
        for platform, packaged, target in (("ios", app / "packaged", "aarch64-apple-ios"),
                                           ("macos", app / "Contents/Resources/packaged", "aarch64-apple-darwin")):
            with self.subTest(platform=platform):
                result = subprocess.run(["sh", str(self.script.with_name("bundle.sh")), platform, str(binary), str(app)],
                                        env=self.environment, capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.log("node")[1:], [str(self.root / "apps/layer-apple-gpu/Cargo.toml"), str(packaged), target])
                self.logs["node"].unlink()

    def test_signed_archive_still_requires_explicit_publish(self):
        result = self.run_release("ipad", team="TEAM")
        self.assertEqual(result.returncode, 0, result.stderr)
        app = self.archive("ipad") / "Products/Applications/Capy Canvas.app"
        self.assertEqual(self.log("codesign")[-2], ["--force", "--sign", "Apple Development", str(app)])
        self.assertEqual(plistlib.loads((self.archive("ipad") / "Info.plist").read_bytes())["ApplicationProperties"]["Team"], "TEAM")
        self.assertFalse((self.archive("ipad").parent / "export.plist").exists())
        self.assertFalse(self.logs["xcode"].exists())

    def test_failed_build_preserves_diagnostics_and_exit_status(self):
        self.environment["CAPY_TEST_CARGO_STATUS"] = "101"
        result = self.run_release("ipad")
        self.assertEqual(result.returncode, 101, result.stderr)
        self.assertIn("fixture cargo diagnostic", (self.root / "dist/apple-ipad/cargo.log").read_text())
        self.assertIn("Apple release failed at line", result.stderr)
        self.assertIn("exit 101", result.stderr)
        self.assertFalse(self.logs["codesign"].exists())

    def test_store_exports_preserve_archives_and_upload_only_when_requested(self):
        for platform in ('ipad', 'mac-store'):
            archive = self.archive(platform)
            archive.mkdir(parents=True)
            marker = archive / 'preserved'
            marker.write_bytes(b'original archive')
            self.environment['CAPY_TEST_PUBLISH'] = '1'
            for action, destination in [('export', 'export'), ('publish', 'upload')]:
                with self.subTest(platform=platform, action=action):
                    result = self.run_release(platform, action, team='TEAM')
                    self.assertEqual(result.returncode, 0, result.stderr)
                    call = self.log("xcode")
                    self.assertEqual(call[0], '-exportArchive')
                    self.assertEqual(Path(call[call.index('-archivePath') + 1]).resolve(), archive)
                    self.assertIn('-allowProvisioningUpdates', call)
                    options = plistlib.loads((archive.parent / 'export.plist').read_bytes())
                    self.assertEqual(options, {'method': 'app-store-connect', 'destination': destination,
                                              'teamID': 'TEAM', 'signingStyle': 'automatic',
                                              'manageAppVersionAndBuildNumber': False})
                    self.assertEqual(marker.read_bytes(), b'original archive')
                    self.assertFalse(self.logs["dmg"].exists())
                    self.assertFalse(self.logs["codesign"].exists())

    def test_mac_store_archive_is_sandboxed_and_separate_from_direct_distribution(self):
        entitlements = str(self.root / "apps/layer-apple-gpu/macOS/CapyCanvas.entitlements")
        for team, identity in ((None, "-"), ('TEAM', "Apple Development")):
            with self.subTest(team=team):
                result = self.run_release('mac-store', team=team)
                self.assertEqual(result.returncode, 0, result.stderr)
                app = self.archive('mac-store') / "Products/Applications/Capy Canvas.app"
                self.assertEqual(self.log("cargo")["environment"]["MACOSX_DEPLOYMENT_TARGET"], "15.0")
                self.assertTrue((self.archive('mac-store') / "dSYMs/Capy Canvas.app.dSYM/Contents/Resources/DWARF/layer_apple_gpu-0123").is_file())
                self.assertEqual(self.log("codesign")[-2], ["--force", "--sign", identity, "--options", "runtime",
                                                            "--entitlements", entitlements, str(app)])
                info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
                self.assertEqual((info["LSApplicationCategoryType"], info["CFBundleIconName"], info["CFBundleSupportedPlatforms"],
                                  info["FixtureActool"], info["CFBundleIdentifier"], info["LSMinimumSystemVersion"]),
                                 ("public.app-category.graphics-design", "AppIcon", ["MacOSX"], ["macosx", "15.0", 10],
                                  "art.capycanvas.CapyCanvas", "15.0"))
                resources = app / "Contents/Resources"
                self.assertTrue(all((resources / name).is_file() for name in ("Assets.car", "PrivacyInfo.xcprivacy", "en.lproj/InfoPlist.strings")))
                self.assertEqual(self.log("node")[2], str(resources / "packaged"))
                self.assertFalse((self.archive('mac-store').parent / 'export.plist').exists())
                self.assertFalse(self.logs["dmg"].exists())
                self.assertFalse((self.root / 'dist/apple-mac').exists())
                self.logs["codesign"].unlink()

    def test_unsigned_mac_package_verifies_the_disk_image(self):
        result = self.run_release("mac")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([call[0] for call in self.log("dmg")], ["info", "create", "verify"])
        self.assertEqual((self.root / "dist/capycanvas-1.2.3-macos-arm64.dmg").read_bytes(), b"fixture DMG")
        staged = self.root / "dist/apple-mac/dmg/Capy Canvas.app/Contents"
        self.assertEqual(plistlib.loads((staged / "Info.plist").read_bytes())["CFBundleVersion"], "10203990")
        self.assertEqual(self.log("codesign")[-2][:3], ["--force", "--sign", "-"])

    def test_mac_beta_disk_image_installs_beside_the_regular_app_and_leaves_drawings_to_it(self):
        self.environment["CAPY_BETA_VERSION"] = "1.2.3-beta.4"
        result = self.run_release("mac")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.root / "dist/capycanvas-1.2.3-beta.4-macos-arm64.dmg").is_file())
        create = self.log("dmg")[1]
        self.assertEqual(create[create.index("-volname") + 1], "Capy Canvas Beta")
        self.assertEqual(sorted(path.name for path in (self.root / "dist/apple-mac/dmg").iterdir()), ["Applications", "Capy Canvas Beta.app"])
        app = self.archive("mac") / "Products/Applications/Capy Canvas Beta.app"
        self.assertTrue((self.archive("mac") / "dSYMs/Capy Canvas Beta.app.dSYM").is_dir())
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        self.assertEqual((info["CFBundleIdentifier"], info["CFBundleName"], info["CFBundleDisplayName"], info["CFBundleVersion"]),
                         ("art.capycanvas.CapyCanvas.Beta", "Capy Canvas Beta", "Capy Canvas Beta", "10203004"))
        self.assertEqual({document["LSHandlerRank"] for document in info["CFBundleDocumentTypes"]}, {"Alternate"})
        self.assertNotIn("UTExportedTypeDeclarations", info)
        self.assertIn("art.capycanvas.project", [kind["UTTypeIdentifier"] for kind in info["UTImportedTypeDeclarations"]])
        for strings in (app / "Contents/Resources").glob("*.lproj/InfoPlist.strings"):
            self.assertEqual(strings.read_text(), 'CFBundleName = "Capy Canvas Beta";\nCFBundleDisplayName = "Capy Canvas Beta";\n', strings)
        self.assertEqual(self.log("codesign")[-2][-1], str(app))

    def test_beta_archive_uses_beta_build_number_with_base_short_version(self):
        self.environment["CAPY_BETA_VERSION"] = "1.2.3-beta.4"
        result = self.run_release("ipad")
        self.assertEqual(result.returncode, 0, result.stderr)
        app = self.archive("ipad") / "Products/Applications/Capy Canvas.app"
        info = plistlib.loads((app / "Info.plist").read_bytes())
        self.assertEqual(info["CFBundleShortVersionString"], "1.2.3")
        self.assertEqual(info["CFBundleVersion"], "10203004")
        archive = plistlib.loads((self.archive("ipad") / "Info.plist").read_bytes())["ApplicationProperties"]
        self.assertEqual(archive["CFBundleShortVersionString"], "1.2.3")
        self.assertEqual(archive["CFBundleVersion"], "10203004")

    def test_failed_disk_image_preserves_diagnostics_and_stops_before_verification(self):
        self.environment["CAPY_TEST_DMG_STATUS"] = "17"
        result = self.run_release("mac")
        self.assertEqual(result.returncode, 17, result.stderr)
        self.assertIn("fixture DMG create diagnostic", (self.root / "dist/apple-mac/dmg.log").read_text())
        self.assertEqual([call[0] for call in self.log("dmg")], ["info", "create"])
        self.assertIn("exit 17", result.stderr)

    def test_mac_disk_image_capacity_covers_logical_payload_without_following_applications(self):
        self.environment['CAPY_TEST_PAYLOAD_BYTES'] = str(257 * 1048576)
        result = self.run_release('mac')
        self.assertEqual(result.returncode, 0, result.stderr)
        staged = self.root / 'dist/apple-mac/dmg'
        self.assertEqual((staged / 'Capy Canvas.app/Contents/Resources/large sparse asset.car').stat().st_size, 257 * 1048576)
        self.assertEqual(os.readlink(staged / 'Applications'), '/Applications')
        calls = self.log("dmg")
        self.assertEqual([call[0] for call in calls], ['info', 'create', 'verify'])
        create = calls[1]
        self.assertLess(int(create[create.index('-size') + 1][:-1]), 1024)

    def test_failed_disk_image_verification_rejects_the_package(self):
        self.environment["CAPY_TEST_VERIFY_STATUS"] = "73"
        result = self.run_release("mac")
        self.assertEqual(result.returncode, 73, result.stderr)
        self.assertIn("fixture DMG verify diagnostic", (self.root / "dist/apple-mac/dmg.log").read_text())
        self.assertIn("exit 73", result.stderr)

    def test_publish_refuses_missing_credentials_or_archive(self):
        for platform in ('ipad', 'mac-store'):
            for team in (None, 'TEAM'):
                with self.subTest(platform=platform, team=team):
                    result = self.run_release(platform, 'publish', team=team)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertFalse(self.logs["xcode"].exists())
                    self.assertFalse(self.logs["cargo"].exists())

    def test_invalid_action_and_mac_upload_are_rejected(self):
        for arguments in (("ipad", "unknown"), ("mac", "publish"), ("mac", "export"), ("iphone",)):
            with self.subTest(arguments=arguments):
                result = self.run_release(*arguments, team="TEAM")
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.logs["xcode"].exists())
                self.assertFalse(self.logs["cargo"].exists())


if __name__ == "__main__":
    unittest.main()

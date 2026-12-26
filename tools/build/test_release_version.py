import json
import unittest

import release_version


class ReleaseVersionTests(unittest.TestCase):
    def test_release_tag_selects_all_platforms_including_web_and_mac_dmg(self):
        out = release_version.resolve("1.1.0", "tag", "v1.1.0", signed=True)
        self.assertEqual(out["label"], "1.1.0")
        self.assertEqual(out["beta"], "false")
        self.assertEqual(out["beta_version"], "")
        self.assertEqual(out["build_number"], "10100990")
        self.assertEqual(json.loads(out["platforms"]), ["android", "ipad", "mac", "linux", "windows"])
        self.assertEqual(out["has_web"], "true")
        self.assertEqual(out["has_apple"], "true")
        self.assertEqual(out["has_apple_store"], "true")
        self.assertEqual(json.loads(out["apple_platforms"]), ["ipad", "mac", "mac-store"])
        self.assertEqual(json.loads(out["apple_store_platforms"]), ["ipad", "mac-store"])
        self.assertTrue(out["notes"])

    def test_beta_tag_reads_tag_message_and_drops_mac_dmg_and_web(self):
        message = "Beta 1.2.0-beta.7\n\nPlatforms: android ipad mac\nPlay-Open-Testing: true\n\nTablet fix."
        out = release_version.resolve("1.2.0", "tag", "v1.2.0-beta.7", signed=True, tag_message=message)
        self.assertEqual(out["label"], "1.2.0-beta.7")
        self.assertEqual(out["beta"], "true")
        self.assertEqual(out["beta_version"], "1.2.0-beta.7")
        self.assertEqual(out["build_number"], "10200007")
        self.assertEqual(json.loads(out["platforms"]), ["android", "ipad", "mac"])
        self.assertEqual(out["has_web"], "false")
        self.assertEqual(out["has_android"], "true")
        self.assertEqual(out["has_linux"], "false")
        self.assertEqual(out["has_windows"], "false")
        self.assertEqual(json.loads(out["apple_platforms"]), ["ipad", "mac-store"])
        self.assertEqual(json.loads(out["apple_store_platforms"]), ["ipad", "mac-store"])
        self.assertEqual(out["play_open_testing"], "true")
        self.assertEqual(out["notes"], "Tablet fix.")

    def test_beta_notes_fall_back_to_appstream_then_default(self):
        with_appstream = release_version.resolve("1.1.0", "tag", "v1.1.0-beta.1", signed=True,
                                                 tag_message="Beta 1.1.0-beta.1\n\nPlatforms: android\n")
        self.assertTrue(with_appstream["notes"])
        self.assertNotEqual(with_appstream["notes"], "Test build 1.1.0-beta.1.")

        without_appstream = release_version.resolve("9.9.9", "tag", "v9.9.9-beta.2", signed=True,
                                                    tag_message="Beta 9.9.9-beta.2\n\nPlatforms: android\n")
        self.assertEqual(without_appstream["notes"], "Test build 9.9.9-beta.2.")

    def test_android_only_beta_sets_non_empty_dummy_apple_matrix(self):
        out = release_version.resolve("1.2.0", "tag", "v1.2.0-beta.1", signed=True,
                                      tag_message="Beta 1.2.0-beta.1\n\nPlatforms: android\n")
        self.assertEqual(out["has_apple"], "false")
        self.assertEqual(out["has_apple_store"], "false")
        self.assertEqual(json.loads(out["apple_platforms"]), ["ipad"])
        self.assertEqual(json.loads(out["apple_store_platforms"]), ["ipad"])

    def test_dispatch_platforms_override_tag_and_windows_packages_only_forces_windows(self):
        tag_msg = "Beta 1.2.0-beta.1\n\nPlatforms: android ipad\n"
        out = release_version.resolve("1.2.0", "tag", "v1.2.0-beta.1", signed=True,
                                      platforms_input="linux", tag_message=tag_msg)
        self.assertEqual(json.loads(out["platforms"]), ["linux"])

        win = release_version.resolve("1.2.0", "branch", "main", signed=False,
                                      platforms_input="android ipad", windows_packages_only=True)
        self.assertEqual(json.loads(win["platforms"]), ["windows"])
        self.assertEqual(win["has_windows"], "true")
        self.assertEqual(win["has_android"], "false")
        self.assertEqual(win["has_apple"], "false")
        self.assertEqual(win["has_web"], "false")

    def test_signed_release_requires_appstream_notes_and_matching_tag(self):
        with self.assertRaisesRegex(ValueError, "Describe the 9.9.9 release"):
            release_version.resolve("9.9.9", "tag", "v9.9.9", signed=True)
        dry = release_version.resolve("9.9.9", "branch", "main", signed=False)
        self.assertEqual(dry["notes"], "")
        with self.assertRaisesRegex(ValueError, "must be v1.2.0"):
            release_version.resolve("1.2.0", "tag", "v1.2.1", signed=True)
        with self.assertRaisesRegex(ValueError, "Unknown platforms"):
            release_version.resolve("1.2.0", "branch", "main", signed=False, platforms_input="ios")


if __name__ == "__main__":
    unittest.main()

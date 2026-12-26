from pathlib import Path
import subprocess
import sys
import unittest

import build_number


class BuildNumberTests(unittest.TestCase):
    def test_worked_table_values_and_monotonicity(self):
        cases = [
            ("1.1.4", 10_104_990),
            ("1.2.0-beta.1", 10_200_001),
            ("1.2.0-beta.37", 10_200_037),
            ("1.2.0-beta.989", 10_200_989),
            ("1.2.0", 10_200_990),
            ("1.2.1-beta.1", 10_201_001),
            ("1.2.1", 10_201_990),
            ("209.99.99-beta.989", 2_099_999_989),
            ("209.99.99", 2_099_999_990),
        ]
        previous = 1_001_003
        for label, expected in cases:
            with self.subTest(label=label):
                actual = build_number.build_number(label)
                self.assertEqual(actual, expected)
                self.assertGreater(actual, previous)
                self.assertLessEqual(actual, 2_100_000_000)
                previous = actual

    def test_parse_returns_base_version_and_beta_number(self):
        release = build_number.parse("1.2.0")
        self.assertEqual((release.major, release.minor, release.patch, release.beta, release.base),
                         (1, 2, 0, None, "1.2.0"))
        beta = build_number.parse("1.2.0-beta.37")
        self.assertEqual((beta.major, beta.minor, beta.patch, beta.beta, beta.base),
                         (1, 2, 0, 37, "1.2.0"))

    def test_rejects_out_of_bounds_and_malformed_labels(self):
        invalid = [
            "",
            "1.2",
            "v1.2.0",
            "0.1.0",
            "210.0.0",
            "210.0.0-beta.1",
            "1.100.0",
            "1.2.100",
            "1.2.0-beta.0",
            "1.2.0-beta.01",
            "1.2.0-beta.990",
            "1.2.0-beta.999",
            "1.2.0-alpha.1",
            "1.2.0-build.1",
            "01.2.0",
            "1.02.0",
            "1.2.00",
            "1.2.0 ",
        ]
        for label in invalid:
            with self.subTest(label=label):
                with self.assertRaises(ValueError):
                    build_number.build_number(label)

    def test_cli_prints_number_and_rejects_bad_input(self):
        script = Path(build_number.__file__)
        ok = subprocess.run([sys.executable, str(script), "1.2.0-beta.37"], capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertEqual(ok.stdout.strip(), "10200037")
        bad = subprocess.run([sys.executable, str(script), "1.2.0-beta.990"], capture_output=True, text=True)
        self.assertNotEqual(bad.returncode, 0)

    def test_next_beta_counts_existing_tags_and_ignores_peeled_or_other_versions(self):
        self.assertEqual(build_number.next_beta("1.2.0", ""), 1)
        beta1 = (
            "1111111111111111111111111111111111111111\trefs/tags/v1.2.0-beta.1\n"
            "2222222222222222222222222222222222222222\trefs/tags/v1.2.0-beta.1^{}\n"
        )
        self.assertEqual(build_number.next_beta("1.2.0", beta1), 2)
        numeric_order = (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/tags/v1.2.0-beta.9\n"
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\trefs/tags/v1.2.0-beta.10\n"
            "cccccccccccccccccccccccccccccccccccccccc\trefs/tags/v1.2.0-beta.10^{}\n"
        )
        self.assertEqual(build_number.next_beta("1.2.0", numeric_order), 11)
        other_versions = (
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/tags/v1.1.0-beta.50\n"
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\trefs/tags/v1.2.1-beta.99\n"
            "cccccccccccccccccccccccccccccccccccccccc\trefs/tags/v1.2.0\n"
            "dddddddddddddddddddddddddddddddddddddddd\trefs/tags/v1.2.0-beta.2\n"
        )
        self.assertEqual(build_number.next_beta("1.2.0", other_versions), 3)
        at_limit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/tags/v1.2.0-beta.989\n"
        with self.assertRaisesRegex(ValueError, "No beta slots remain"):
            build_number.next_beta("1.2.0", at_limit)
        with self.assertRaisesRegex(ValueError, "base version"):
            build_number.next_beta("1.2.0-beta.1", "")

    def test_cli_next_beta_reads_piped_stdin(self):
        script = Path(build_number.__file__)
        refs = (
            "1111111111111111111111111111111111111111\trefs/tags/v1.2.0-beta.1\n"
            "2222222222222222222222222222222222222222\trefs/tags/v1.2.0-beta.1^{}\n"
        )
        ok = subprocess.run([sys.executable, str(script), "next-beta", "1.2.0"], input=refs, capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertEqual(ok.stdout.strip(), "2")
        overflow = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\trefs/tags/v1.2.0-beta.989\n"
        bad = subprocess.run([sys.executable, str(script), "next-beta", "1.2.0"], input=overflow, capture_output=True, text=True)
        self.assertNotEqual(bad.returncode, 0)


if __name__ == "__main__":
    unittest.main()

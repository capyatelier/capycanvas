import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]


class MotionCadenceTests(unittest.TestCase):
    def test_every_120_hz_journey_and_only_those_run_at_motion_cadence(self):
        script = (ROOT / "apps/layer-linux-gpu/bench/native-input.js").read_text()
        cadence = re.search(r"const motionCadence = \[(.*?)\]", script, re.S).group(1)
        listed = set(re.findall(r"'(native_\w+)'", cadence))
        sources = "".join(path.read_text() for directory in ("apps", "crates") for path in (ROOT / directory).rglob("*.rs"))
        motion = set(re.findall(r'#\[ignore = "private 120 Hz Mutter; workspace-motion\.sh [^"]*--native-test=(\w+)"\]', sources))
        self.assertTrue(motion)
        self.assertEqual(listed, motion)


if __name__ == "__main__":
    unittest.main()

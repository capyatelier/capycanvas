from pathlib import Path
import sys
import struct
import tempfile
import zlib
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from icon_assets import mac_app_icon_entries, write_mac_app_icon


class IconAssetTests(unittest.TestCase):
    def test_mac_app_icon_has_all_point_sizes_and_scales(self):
        entries = mac_app_icon_entries()
        self.assertEqual({(entry["idiom"], entry["size"], entry["scale"]) for entry in entries},
                         {("mac", f"{size}x{size}", f"{scale}x")
                          for size in (16, 32, 128, 256, 512) for scale in (1, 2)})
        self.assertEqual(len({entry["filename"] for entry in entries}), 10)

    def test_mac_app_icon_renders_with_the_mac_sdk_inside_an_ios_build(self):
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.dict("os.environ", {"SDKROOT": "/Applications/Xcode.app/iPhoneOS.sdk"}), \
                mock.patch("icon_assets.subprocess.run") as run:
            write_mac_app_icon(Path("AppIcon.png"), Path(directory))
        command, options = run.call_args.args[0], run.call_args.kwargs
        self.assertEqual(command[:4], ["xcrun", "--sdk", "macosx", "swift"])
        self.assertNotIn("SDKROOT", options["env"])

    @unittest.skipUnless(sys.platform == "darwin", "Native icon renderer needs Xcode")
    def test_mac_app_icon_renders_transparent_rounded_art(self):
        source = Path(__file__).resolve().parents[1] / "iOS/AppIcon.png"
        with tempfile.TemporaryDirectory() as directory:
            destination = Path(directory)
            entries = write_mac_app_icon(source, destination)["images"]
            for entry in entries:
                with self.subTest(entry=entry):
                    size = int(entry["size"].split("x")[0]) * int(entry["scale"][0])
                    data = (destination / entry["filename"]).read_bytes()
                    self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
                    self.assertEqual(struct.unpack(">II", data[16:24]), (size, size))
                    self.assertEqual(data[24:26], bytes((8, 6)))
                    chunks, offset = [], 8
                    while offset < len(data):
                        length = struct.unpack(">I", data[offset:offset + 4])[0]
                        if data[offset + 4:offset + 8] == b"IDAT":
                            chunks.append(data[offset + 8:offset + 8 + length])
                        offset += length + 12
                    self.assertEqual(zlib.decompress(b"".join(chunks))[4], 0)


if __name__ == '__main__':
    unittest.main()

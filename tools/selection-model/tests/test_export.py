import struct
import sys
import unittest
from pathlib import Path

import numpy as np
import torch

FOLDER = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(FOLDER))

from export import APP_FILE, UNPACKED_ONE, app_file, laid_out
from model import SelectionModel


class Export(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.model = SelectionModel().eval()
        cls.model.load(FOLDER / "weights/selection.safetensors")
        cls.file = app_file(cls.model)
        _, count, _, start, _ = struct.unpack("<5I", cls.file[4:24])
        cls.start, cls.records = start, {}
        for number in range(count):
            name, length, *record = struct.unpack("<6I", cls.file[24 + number * 24 : 48 + number * 24])
            cls.records[cls.file[24 + count * 24 + name :][:length].decode()] = record

    def values(self, name, kind="<f4"):
        bits, place, _, count = self.records[name]
        return np.frombuffer(self.file, kind, count * bits // 8 // np.dtype(kind).itemsize, self.start + place * 4)

    def test_app_ships_these_weights(self):
        self.assertEqual(APP_FILE.read_bytes(), self.file)

    def test_four_bit_layer_unpacks_to_its_weights(self):
        name = "image_encoder.layers.3.blocks.0.mlp.fc1"
        weight = self.model.get_submodule(name).weight.detach()
        pairs = self.values(f"{name}.w", np.uint8).reshape(-1, 2, 4).astype(np.int8)
        steps = np.stack([pairs >> 4, (pairs << 4).astype(np.int8) >> 4], 2).reshape(-1, 4, 4)
        scales = np.frombuffer(self.file, "<f4", len(weight), self.start + self.records[f"{name}.w"][2] * 4) / UNPACKED_ONE[4]
        blocks = laid_out(weight[None], 4).view(-1, 4, 4).numpy()
        rows = np.repeat(scales.reshape(-1, 1, 4), 4, 1)
        rows = np.tile(rows, (len(blocks) // len(rows), 1, 1))
        self.assertLess(np.abs(steps * rows - blocks).max(), 1e-3 * np.abs(blocks).max())

    def test_layers_without_bias_get_zeros(self):
        self.assertFalse(self.values("image_encoder.neck.0.b").any())
        self.assertEqual(self.values("prompt.point_embeddings").size, 4 * 256)
        self.assertTrue(torch.equal(torch.from_numpy(self.values("decoder.iou_token").copy()), self.model.mask_decoder.iou_token.weight.detach()[0]))


if __name__ == "__main__":
    unittest.main()

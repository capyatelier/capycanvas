import argparse
import struct
from pathlib import Path

import cv2
import numpy as np
import torch
from torch import nn

from export import UNPACKED_ONE, rounded
from model import NOT_A_POINT, ConvNorm, SelectionModel
from selecting import CERTAIN, in_picture, read_picture, small_shape
from shrink import bits_for

HERE = Path(__file__).resolve().parent
DEFAULT_WEIGHTS = HERE / "weights/selection.safetensors"
DEFAULT_OUT = HERE.parents[1] / "crates/layer-render-wgpu/src/fixtures/look_ref.bin"


def apply_exported_quantization(model):
    def quantize(weight, transposed):
        bits = max(8, bits_for(weight, 4)) if transposed else bits_for(weight, 4)
        if bits == 16:
            return weight.half().float()
        grid = weight[None] if weight.ndim == 2 else weight.permute(2, 3, *((1, 0) if transposed else (0, 1))).flatten(0, 1)
        groups, outputs, inputs = grid.shape
        rows = grid.reshape(-1, inputs) if transposed else grid.transpose(0, 1).reshape(outputs, -1)
        steps, scales = rounded(rows, bits)
        deq = steps.clamp(min=-UNPACKED_ONE[bits]) * (scales / UNPACKED_ONE[bits])[:, None]
        if weight.ndim == 2:
            return deq.view_as(weight)
        if transposed:
            return deq.view(weight.shape[2], weight.shape[3], weight.shape[1], weight.shape[0]).permute(3, 2, 0, 1).contiguous()
        return deq.view(outputs, weight.shape[2], weight.shape[3], inputs).permute(0, 3, 1, 2).contiguous()

    with torch.no_grad():
        for name, module in model.named_modules():
            if isinstance(module, ConvNorm):
                gain = module.bn.weight / torch.sqrt(module.bn.running_var + module.bn.eps)
                fused = quantize(module.c.weight * gain.view(-1, 1, 1, 1), False)
                module.c.weight.copy_(fused / gain.view(-1, 1, 1, 1))
            elif isinstance(module, (nn.Linear, nn.Conv2d, nn.ConvTranspose2d)) and not name.endswith(".c"):
                module.weight.copy_(quantize(module.weight, isinstance(module, nn.ConvTranspose2d)))


def make_scene():
    w, h = 440, 320
    y, x = np.mgrid[:h, :w]
    img = np.stack([(55 + x // 4), (85 + y // 4), (135 + ((x ^ y) & 15))], axis=-1).astype(np.uint8)
    img[(x - 170) ** 2 + (y - 140) ** 2 <= 68 ** 2] = [215, 95, 65]
    img[((x - 310) * 48) ** 2 + ((y - 195) * 75) ** 2 <= (75 * 48) ** 2] = [225, 190, 55]
    img[185:285, 45:135] = [45, 185, 155]
    return img


def make_prev():
    w, h = 440, 320
    y, x = np.mgrid[:h, :w]
    inside = ((x - 170) ** 2 + (y - 140) ** 2 <= 50 ** 2) | ((x >= 60) & (x < 120) & (y >= 195) & (y < 270))
    return inside.astype(np.float32)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("weights", nargs="?", type=Path, default=DEFAULT_WEIGHTS)
    parser.add_argument("output", nargs="?", type=Path, default=DEFAULT_OUT)
    args = parser.parse_args()

    model = SelectionModel().eval()
    model.load(args.weights)
    apply_exported_quantization(model)

    scene = make_scene()
    prev_full = make_prev()
    cases = [
        (256, (60, 30, 200, 200), False, [(170.0, 140.0, 1)], []),
        (384, (20, 10, 400, 260), True, [(310.0, 195.0, 1), (170.0, 140.0, 0)], [(70, 45, 5, 0), (36, 32, 4, 1)]),
        (768, (35, 25, 120, 240), True, [(90.0, 230.0, 1)], [(48, 150, 8, 0)]),
    ]

    out = bytearray(b"CMLK")
    out += struct.pack("<2I", 1, len(cases))
    with torch.inference_mode():
        for side, (rx, ry, rw, rh), has_prev, points, discs in cases:
            crop = scene[ry : ry + rh, rx : rx + rw]
            vw, vh = small_shape(crop, side // 4)
            reading = read_picture(model, crop, side)
            cells = reading[1].shape[-2:]
            scale = side / max(rw, rh)

            pts_xy = np.array([[(px - rx), (py - ry)] for px, py, _ in points], dtype=np.float32)
            pts_in = np.concatenate([in_picture(pts_xy, scale), np.zeros((1, 2), dtype=np.float32)], axis=0)
            kinds = [k for _, _, k in points] + [NOT_A_POINT]
            pts_t = torch.from_numpy(pts_in[None])
            kinds_t = torch.tensor([kinds], dtype=torch.long)

            marks = np.zeros((1, 2, *cells), dtype=np.float32)
            for cx, cy, rad, ch in discs:
                yy, xx = np.mgrid[:vh, :vw]
                hit = (xx - cx) ** 2 + (yy - cy) ** 2 <= rad ** 2
                marks[0, ch, :vh, :vw][hit] = 1.0
                marks[0, 1 - ch, :vh, :vw][hit] = 0.0
            marks_t = torch.from_numpy(marks)

            if has_prev:
                prev_crop = prev_full[ry : ry + rh, rx : rx + rw]
                prev_small = cv2.resize(prev_crop, (vw, vh), interpolation=cv2.INTER_AREA).astype(np.float32)
                prev_pad = np.full((1, 1, *cells), -CERTAIN, dtype=np.float32)
                prev_pad[0, 0, :vh, :vw] = (prev_small * 2.0 - 1.0) * CERTAIN
                prev_t = torch.from_numpy(prev_pad)
            else:
                prev_small = None
                prev_t = torch.full((1, 1, *cells), -CERTAIN, dtype=torch.float32)

            guesses, ratings = model.decode(reading, pts_t, kinds_t, prev_t, side, marks_t)
            g_np = guesses[0, :, :vh, :vw].float().cpu().numpy().astype("<f2")
            r_np = ratings[0].float().cpu().numpy().astype("<f4")

            out += struct.pack("<10I", side, rx, ry, rw, rh, vw, vh, int(has_prev), len(points), len(discs))
            for px, py, k in points:
                out += struct.pack("<2fI", px, py, k)
            for cx, cy, rad, ch in discs:
                out += struct.pack("<4I", cx, cy, rad, ch)
            out += r_np.tobytes()
            out += g_np.tobytes()
            if has_prev:
                out += prev_small.astype("<f2").tobytes()

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(out)
    print(f"{args.output}: {len(out):,} bytes")


if __name__ == "__main__":
    main()

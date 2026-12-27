import argparse
import struct
from pathlib import Path

import numpy as np
import torch
from torch import nn

from model import ChannelNorm, ConvNorm, SelectionModel, WindowAttention
from shrink import SEARCH, bits_for

APP_FILE = Path(__file__).resolve().parents[2] / "assets/models/selection.bin"
MAGIC, VERSION = b"CMSW", 4
LANES = 4
UNPACKED_ONE = {4: 127 / 16, 8: 127}


def rounded(rows, bits):
    largest = 2 ** (bits - 1) - 1
    high, low = ((sign * rows).amax(1, keepdim=True).clamp(min=0) for sign in (1, -1))
    scales = [high / step for step in range(1, largest + 1)] + [low / step for step in range(1, largest + 2)]
    scales += [torch.maximum(high, low) * share / largest for share in SEARCH.tolist()]
    best, least = scales[0], torch.full_like(high, torch.inf)
    for scale in scales:
        scale = scale.clamp(min=1e-9)
        steps = torch.round(rows / scale).clamp(-largest - 1, largest)
        error = ((steps.clamp(min=-UNPACKED_ONE[bits]) * scale - rows) ** 2).sum(1, keepdim=True)
        best, least = torch.where(error < least, scale, best), torch.minimum(error, least)
    return torch.round(rows / best).clamp(-largest - 1, largest), best[:, 0] * UNPACKED_ONE[bits]


def laid_out(grid, lanes):
    groups, outputs, inputs = grid.shape
    grid = nn.functional.pad(grid, (0, -inputs % lanes, 0, -outputs % LANES))
    return grid.view(groups, -1, LANES, grid.shape[2] // lanes, lanes).permute(0, 3, 1, 4, 2).contiguous()


def packed(weight, kind):
    depthwise, transposed = kind == "depthwise", kind == "transposed"
    bits = max(8, bits_for(weight, 4)) if transposed else bits_for(weight, 4)
    grid = weight[None] if weight.ndim == 2 else weight.permute(2, 3, *((1, 0) if transposed else (0, 1))).flatten(0, 1)
    lanes = 1 if depthwise else LANES
    if bits == 16:
        grid = laid_out(grid, lanes)
        return bits, grid.numel(), grid.numpy().astype("<f2").tobytes(), b""
    groups, outputs, inputs = grid.shape
    rows = grid.reshape(-1, inputs) if transposed else grid.transpose(0, 1).reshape(outputs, -1)
    steps, scales = rounded(rows, bits)
    steps = steps.view(groups, outputs, inputs) if transposed else steps.view(outputs, groups, inputs).transpose(0, 1)
    steps = laid_out(steps, lanes).numpy().astype(np.int8).view(np.uint8)
    data = steps if bits == 8 else steps[..., 0::2, :] << 4 | steps[..., 1::2, :] & 15
    scales = nn.functional.pad(scales.view(-1, outputs), (0, -outputs % LANES))
    return bits, steps.size, data.tobytes(), scales.numpy().astype("<f4").tobytes()


def exact(values, multiple=1):
    values = nn.functional.pad(values.flatten(), (0, -values.numel() % multiple))
    return 32, values.numel(), values.numpy().astype("<f4").tobytes(), b""


def tensors(model):
    strokes, decoder = model.prompt_encoder, model.mask_decoder
    yield "prompt.pe_gaussian", exact(strokes.pe_layer.positional_encoding_gaussian_matrix)
    yield "prompt.point_embeddings", exact(torch.cat([kind.weight for kind in strokes.point_embeddings]))
    yield "prompt.not_a_point", exact(strokes.not_a_point_embed.weight)
    yield "prompt.no_mask", exact(strokes.no_mask_embed.weight)
    yield "decoder.iou_token", exact(decoder.iou_token.weight)
    yield "decoder.mask_tokens", exact(decoder.mask_tokens.weight)
    for name, module in model.named_modules():
        if isinstance(module, WindowAttention):
            yield f"{name}.bias", exact(module.attention_biases[:, module.distance_index[0]])
        elif isinstance(module, (nn.LayerNorm, ChannelNorm)):
            yield f"{name}.w", exact(module.weight, LANES)
            yield f"{name}.b", exact(module.bias, LANES)
        elif isinstance(module, ConvNorm):
            gain = module.bn.weight / torch.sqrt(module.bn.running_var + module.bn.eps)
            yield f"{name}.w", packed(module.c.weight * gain.view(-1, 1, 1, 1), "depthwise" if module.c.groups > 1 else "plain")
            yield f"{name}.b", exact(module.bn.bias - module.bn.running_mean * gain, LANES)
        elif isinstance(module, (nn.Linear, nn.Conv2d, nn.ConvTranspose2d)) and not name.endswith(".c"):
            outputs = module.weight.shape[isinstance(module, nn.ConvTranspose2d)]
            yield f"{name}.w", packed(module.weight, "transposed" if isinstance(module, nn.ConvTranspose2d) else "plain")
            yield f"{name}.b", exact(torch.zeros(outputs) if module.bias is None else module.bias, LANES)


def app_file(model):
    names, data, records = b"", b"", []
    with torch.no_grad():
        for name, (bits, count, values, scales) in tensors(model):
            places = []
            for part in (values, scales):
                places.append(len(data) // 4 if part else 0)
                data += part + bytes(-len(part) % 8)
            records.append(struct.pack("<6I", len(names), len(name), bits, *places, count))
            names += name.encode()
    start = 24 + 24 * len(records) + len(names)
    header = MAGIC + struct.pack("<5I", VERSION, len(records), len(names), start + -start % 8, len(data) // 4)
    return header + b"".join(records) + names + bytes(-start % 8) + data


if __name__ == "__main__":
    arguments = argparse.ArgumentParser()
    arguments.add_argument("weights")
    arguments.add_argument("result", nargs="?", type=Path, default=APP_FILE)
    arguments = arguments.parse_args()
    model = SelectionModel().eval()
    model.load(arguments.weights)
    arguments.result.parent.mkdir(parents=True, exist_ok=True)
    arguments.result.write_bytes(app_file(model))
    print(f"{arguments.result}: {arguments.result.stat().st_size:,} bytes")

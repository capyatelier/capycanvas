import math

import torch
import torch.nn.functional as F
from torch import nn

SURE = 12.0
MEAN, STD = (123.675, 116.28, 103.53), (58.395, 57.12, 57.375)
SPOTS, SPOT_SIZE = 6, 0.006
PALETTE, LOWEST, SPAN = (12, 16, 16), (0.0, -64.0, -64.0), (100.0, 128.0, 128.0)
SIGNALS = 3
REACH, UNSURE = 0.015, 2


def matched(layer, side):
    return layer if layer.shape[-1] == side else F.interpolate(layer, (side, side), mode="bilinear")


def as_layers(values, like):
    return like.new_tensor(values).view(1, -1, 1, 1)


def smooth(layer, sigma):
    reach = max(1, round(3 * sigma))
    steps = torch.arange(-reach, reach + 1, device=layer.device, dtype=layer.dtype)
    weights = torch.exp(-(steps**2) / (2 * sigma**2))
    weights, count = weights / weights.sum(), layer.shape[1]
    layer = F.pad(layer, (reach,) * 4, mode="replicate")
    layer = F.conv2d(layer, weights.view(1, 1, 1, -1).expand(count, 1, 1, -1), groups=count)
    return F.conv2d(layer, weights.view(1, 1, -1, 1).expand(count, 1, -1, 1), groups=count)


def lab(picture):
    light = ((picture * as_layers(STD, picture) + as_layers(MEAN, picture)) / 255).clamp(0, 1)
    light = torch.where(light > 0.04045, ((light + 0.055) / 1.055).clamp(min=1e-6) ** 2.4, light / 12.92)
    mix = light.new_tensor([[0.412453, 0.35758, 0.180423], [0.212671, 0.71516, 0.072169], [0.019334, 0.119193, 0.950227]])
    x = torch.einsum("ij,bjhw->bihw", mix / light.new_tensor([[0.950456], [1.0], [1.088754]]), light)
    x = torch.where(x > 0.008856, x.clamp(min=1e-6) ** (1 / 3), 7.787 * x + 16 / 116)
    return torch.stack([116 * x[:, 1] - 16, 500 * (x[:, 0] - x[:, 1]), 200 * (x[:, 1] - x[:, 2])], 1)


def box(layer, reach):
    return F.avg_pool2d(F.pad(layer, (reach,) * 4, mode="replicate"), 2 * reach + 1, 1)


def moved(layer, x, y):
    reach = max(abs(x), abs(y), 1)
    height, width = layer.shape[-2:]
    return F.pad(layer, (reach,) * 4, mode="replicate")[..., reach + y : reach + y + height, reach + x : reach + x + width]


def sides(inside):
    return inside**4, (1 - inside) ** 4


def contrast(picture):
    edges = F.pad(picture, (1,) * 4, mode="replicate")
    across, down = edges[..., 1:-1, 2:] - edges[..., 1:-1, :-2], edges[..., 2:, 1:-1] - edges[..., :-2, 1:-1]
    step = (across**2 + down**2).sum(1, keepdim=True).sqrt()
    usual = matched(box(F.avg_pool2d(step, 4), 4), picture.shape[-1])
    return (step / (usual + 0.05)).clamp(max=6) / 3 - 0.5


def nearby_colors(colors, small, inside):
    side, size = colors.shape[-1], colors.shape[-1] * SPOT_SIZE
    unlikely = []
    for part in sides(inside):
        weight = smooth(part, size * 0.7)
        color = smooth(small * part, size * 0.7) / (weight + 1e-3)
        spread = smooth(small**2 * part, size * 0.7) / (weight + 1e-3) - color**2
        spread, best = spread.clamp(min=0).mean(1, keepdim=True) + 8, None
        for spot in range(SPOTS):
            turn = 2 * math.pi * spot / SPOTS
            x, y = round(size * 1.4 * math.cos(turn)), round(size * 1.4 * math.sin(turn))
            there, about, known = (matched(moved(layer, x, y), side) for layer in (color, spread, weight))
            cost = ((colors - there) ** 2).mean(1, keepdim=True) / about + about.log() + 6 * (known < 0.02)
            best = cost if best is None else torch.minimum(best, cost)
        unlikely.append(best)
    return ((unlikely[1] - unlikely[0]) / 4).clamp(-3, 3) / 1.5


def whole_view_colors(colors, small, inside):
    colors, small = ((layer - as_layers(LOWEST, layer)) / as_layers(SPAN, layer) for layer in (smooth(colors, 0.8), small))
    count = torch.tensor(PALETTE, device=colors.device).view(1, 3, 1, 1)
    cell = torch.minimum((small * count).floor().long().clamp(min=0), count - 1)
    cell = ((cell[:, 0] * PALETTE[1] + cell[:, 1]) * PALETTE[2] + cell[:, 2]).flatten(1)
    shares = []
    for part in sides(inside):
        share = colors.new_zeros(len(colors), math.prod(PALETTE)).scatter_add_(1, cell, part.flatten(1)).view(-1, 1, *PALETTE)
        for shape in ((3, 1, 1), (1, 3, 1), (1, 1, 3)):
            around = [reach for length in reversed(shape) for reach in (length // 2,) * 2]
            share = F.conv3d(F.pad(share, around, mode="replicate"), share.new_tensor([0.25, 0.5, 0.25]).view(1, 1, *shape))
        shares.append(share / share.sum((2, 3, 4), keepdim=True).clamp(min=1e-6))
    odds = ((shares[0] + 2e-5) / (shares[1] + 2e-5)).log()
    place = (colors * 2 - 1).permute(0, 2, 3, 1)[:, None].flip(-1)
    return F.grid_sample(odds, place, padding_mode="border", align_corners=False)[:, :, 0].clamp(-6, 6) / 3


def signals(picture, guess):
    with torch.autocast(picture.device.type, enabled=False):
        picture, colors = picture.float(), lab(picture.float())
        small = F.avg_pool2d(colors, 4)
        inside = matched(guess.float().clamp(-SURE, SURE), small.shape[-1]).sigmoid()
        return torch.cat([contrast(picture), nearby_colors(colors, small, inside), whole_view_colors(colors, small, inside)], 1)


def open_to_change(guess):
    reach = round(guess.shape[-1] * REACH)
    inside = F.pad((guess > 0).to(guess), (reach,) * 4, mode="replicate")
    near = F.max_pool2d(inside, 2 * reach + 1, 1) + F.max_pool2d(-inside, 2 * reach + 1, 1) > 0
    return F.interpolate((near | (guess.abs() < UNSURE)).to(guess), scale_factor=4)


class EdgeChecker(nn.Module):
    def __init__(self, wide=64, half=24, full=12, reaches=(1, 2, 4)):
        super().__init__()
        self.gather = nn.Conv2d(32 + 64 + 2 + SIGNALS, wide, 1)
        self.think = nn.ModuleList(nn.Conv2d(wide, wide, 3, padding=reach, dilation=reach) for reach in reaches)
        self.to_half, self.see_half = nn.Conv2d(wide, half, 1), nn.Conv2d(12 + SIGNALS, half, 3, padding=1)
        self.mix_half = nn.ModuleList(nn.Conv2d(half, half, 3, padding=1) for _ in range(2))
        self.to_full, self.see_full = nn.Conv2d(half, full, 1), nn.Conv2d(3 + SIGNALS, full, 3, padding=1)
        self.mix_full, self.out = nn.Conv2d(full, full, 3, padding=1), nn.Conv2d(full, 1, 1)
        nn.init.zeros_(self.out.weight)
        nn.init.zeros_(self.out.bias)

    def forward(self, picture, cells, fine, guess):
        seen = signals(picture, guess).to(picture)
        cells, fine, guess = (matched(layer, picture.shape[-1] // 4) for layer in (cells, fine, guess.clamp(-SURE, SURE)))
        x = F.gelu(self.gather(torch.cat([cells * 10, fine * 2, guess / 6, guess.sigmoid() * 2 - 1, F.avg_pool2d(seen, 4)], 1)))
        for layer in self.think:
            x = x + F.gelu(layer(x))
        x = F.gelu(matched(self.to_half(x), picture.shape[-1] // 2) + self.see_half(torch.cat([F.pixel_unshuffle(picture, 2), F.avg_pool2d(seen, 2)], 1)))
        for layer in self.mix_half:
            x = x + F.gelu(layer(x))
        x = F.gelu(matched(self.to_full(x), picture.shape[-1]) + self.see_full(torch.cat([picture, seen], 1)))
        x = x + F.gelu(self.mix_full(x))
        return matched(guess, picture.shape[-1]) + self.out(x) * open_to_change(guess)

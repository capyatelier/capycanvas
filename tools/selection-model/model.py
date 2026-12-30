# Based on MobileSAM (Apache License 2.0), changed by Capy Canvas. See LICENSE-MobileSAM.
import itertools
import math

import torch
import torch.nn.functional as F
from safetensors.torch import load_file
from torch import nn

WIDTH = 256
CELL = 16
GUESSES = 4
NOT_A_POINT = -1


class ConvNorm(nn.Module):
    def __init__(self, inputs, outputs, side=1, stride=1, groups=1):
        super().__init__()
        self.c = nn.Conv2d(inputs, outputs, side, stride, side // 2, groups=groups, bias=False)
        self.bn = nn.BatchNorm2d(outputs)

    def forward(self, x):
        return self.bn(self.c(x))


class ChannelNorm(nn.Module):
    def __init__(self, width):
        super().__init__()
        self.weight = nn.Parameter(torch.ones(width))
        self.bias = nn.Parameter(torch.zeros(width))

    def forward(self, x):
        return F.layer_norm(x.permute(0, 2, 3, 1), self.weight.shape, self.weight, self.bias, 1e-6).permute(0, 3, 1, 2)


class ConvBlock(nn.Module):
    def __init__(self, width):
        super().__init__()
        self.conv1 = ConvNorm(width, width * 4)
        self.conv2 = ConvNorm(width * 4, width * 4, 3, groups=width * 4)
        self.conv3 = ConvNorm(width * 4, width)

    def forward(self, x):
        return F.gelu(x + self.conv3(F.gelu(self.conv2(F.gelu(self.conv1(x))))))


class Downsample(nn.Module):
    def __init__(self, inputs, outputs, stride):
        super().__init__()
        self.conv1 = ConvNorm(inputs, outputs)
        self.conv2 = ConvNorm(outputs, outputs, 3, stride, groups=outputs)
        self.conv3 = ConvNorm(outputs, outputs)

    def forward(self, x):
        return self.conv3(F.gelu(self.conv2(F.gelu(self.conv1(x)))))


class WindowAttention(nn.Module):
    def __init__(self, width, heads, window):
        super().__init__()
        self.heads = heads
        self.norm = nn.LayerNorm(width)
        self.qkv = nn.Linear(width, width * 3)
        self.proj = nn.Linear(width, width)
        cells = list(itertools.product(range(window), repeat=2))
        distances = {}
        index = [distances.setdefault((abs(y - other_y), abs(x - other_x)), len(distances)) for y, x in cells for other_y, other_x in cells]
        self.attention_biases = nn.Parameter(torch.zeros(heads, len(distances)))
        self.register_buffer("distance_index", torch.tensor(index).view(len(cells), len(cells)), persistent=False)

    def forward(self, x):
        batch, cells, width = x.shape
        query, key, value = self.qkv(self.norm(x)).view(batch, cells, self.heads, 3, width // self.heads).permute(3, 0, 2, 1, 4)
        mixed = F.scaled_dot_product_attention(query, key, value, attn_mask=self.attention_biases[:, self.distance_index])
        return self.proj(mixed.transpose(1, 2).reshape(batch, cells, width))


class FeedForward(nn.Module):
    def __init__(self, width):
        super().__init__()
        self.norm = nn.LayerNorm(width)
        self.fc1 = nn.Linear(width, width * 4)
        self.fc2 = nn.Linear(width * 4, width)

    def forward(self, x):
        return self.fc2(F.gelu(self.fc1(self.norm(x))))


class AttentionBlock(nn.Module):
    def __init__(self, width, heads, window):
        super().__init__()
        self.window = window
        self.attn = WindowAttention(width, heads, window)
        self.local_conv = ConvNorm(width, width, 3, groups=width)
        self.mlp = FeedForward(width)

    def forward(self, x):
        batch, width, height, length = x.shape
        side = self.window
        padded = F.pad(x, (0, -length % side, 0, -height % side))
        rows, columns = padded.shape[2] // side, padded.shape[3] // side
        windows = padded.view(batch, width, rows, side, columns, side).permute(0, 2, 4, 3, 5, 1).reshape(-1, side * side, width)
        mixed = self.attn(windows).view(batch, rows, columns, side, side, width).permute(0, 5, 1, 3, 2, 4)
        x = self.local_conv(x + mixed.reshape(padded.shape)[:, :, :height, :length])
        return x + self.mlp(x.flatten(2).transpose(1, 2)).transpose(1, 2).view_as(x)


class Stage(nn.Module):
    def __init__(self, blocks, downsample):
        super().__init__()
        self.blocks = nn.ModuleList(blocks)
        self.downsample = downsample

    def forward(self, x):
        for block in self.blocks:
            x = block(x)
        return x, self.downsample(x) if self.downsample else x


class PictureEncoder(nn.Module):
    def __init__(self, widths=(64, 128, 160, 320), depths=(2, 2, 6, 2), heads=(2, 4, 5, 10), windows=(7, 7, 14, 7)):
        super().__init__()
        self.patch_embed = nn.Module()
        self.patch_embed.seq = nn.Sequential(ConvNorm(3, widths[0] // 2, 3, 2), nn.GELU(), ConvNorm(widths[0] // 2, widths[0], 3, 2))
        self.layers = nn.ModuleList()
        for level, width in enumerate(widths):
            blocks = [ConvBlock(width) if level == 0 else AttentionBlock(width, heads[level], windows[level]) for _ in range(depths[level])]
            last = level == len(widths) - 1
            self.layers.append(Stage(blocks, None if last else Downsample(width, widths[level + 1], 1 if level == 2 else 2)))
        self.neck = nn.Sequential(nn.Conv2d(widths[-1], WIDTH, 1, bias=False), ChannelNorm(WIDTH), nn.Conv2d(WIDTH, WIDTH, 3, padding=1, bias=False), ChannelNorm(WIDTH))

    def forward(self, picture):
        x = self.patch_embed.seq(picture)
        details = []
        for stage in self.layers:
            detail, x = stage(x)
            details.append(detail)
        return self.neck(x), details[0], details[1]


class Attention(nn.Module):
    def __init__(self, inner, heads=8):
        super().__init__()
        self.heads = heads
        self.q_proj, self.k_proj, self.v_proj = (nn.Linear(WIDTH, inner) for _ in range(3))
        self.out_proj = nn.Linear(inner, WIDTH)

    def forward(self, query, key, value, real=None):
        query, key, value = (
            project(x).view(x.shape[0], x.shape[1], self.heads, -1).transpose(1, 2)
            for project, x in ((self.q_proj, query), (self.k_proj, key), (self.v_proj, value))
        )
        return self.out_proj(F.scaled_dot_product_attention(query, key, value, attn_mask=real).transpose(1, 2).flatten(2))


class ExchangeLayer(nn.Module):
    def __init__(self, hidden):
        super().__init__()
        self.self_attn = Attention(WIDTH)
        self.cross_attn_token_to_image = Attention(WIDTH // 2)
        self.cross_attn_image_to_token = Attention(WIDTH // 2)
        self.norm1, self.norm2, self.norm3, self.norm4 = (nn.LayerNorm(WIDTH) for _ in range(4))
        self.mlp = nn.Module()
        self.mlp.lin1, self.mlp.lin2 = nn.Linear(WIDTH, hidden), nn.Linear(hidden, WIDTH)

    def forward(self, tokens, picture, token_place, picture_place, first, real):
        if first:
            tokens = self.norm1(self.self_attn(tokens, tokens, tokens, real))
        else:
            placed = tokens + token_place
            tokens = self.norm1(tokens + self.self_attn(placed, placed, tokens, real))
        tokens = self.norm2(tokens + self.cross_attn_token_to_image(tokens + token_place, picture + picture_place, picture))
        tokens = self.norm3(tokens + self.mlp.lin2(F.relu(self.mlp.lin1(tokens))))
        return tokens, self.norm4(picture + self.cross_attn_image_to_token(picture + picture_place, tokens + token_place, tokens, real))


class Readout(nn.Module):
    def __init__(self, outputs):
        super().__init__()
        self.layers = nn.ModuleList([nn.Linear(WIDTH, WIDTH), nn.Linear(WIDTH, WIDTH), nn.Linear(WIDTH, outputs)])

    def forward(self, x):
        return self.layers[2](F.relu(self.layers[1](F.relu(self.layers[0](x)))))


class StrokeEncoder(nn.Module):
    def __init__(self):
        super().__init__()
        self.pe_layer = nn.Module()
        self.pe_layer.register_buffer("positional_encoding_gaussian_matrix", torch.zeros(2, WIDTH // 2))
        self.point_embeddings = nn.ModuleList(nn.Embedding(1, WIDTH) for _ in range(4))
        self.not_a_point_embed, self.no_mask_embed = nn.Embedding(1, WIDTH), nn.Embedding(1, WIDTH)
        self.mask_downscaling = nn.Sequential(nn.Conv2d(1, 4, 2, 2), ChannelNorm(4), nn.GELU(), nn.Conv2d(4, 16, 2, 2), ChannelNorm(16), nn.GELU(), nn.Conv2d(16, WIDTH, 1))
        self.marks = nn.Sequential(nn.Conv2d(2, 16, 2, 2), ChannelNorm(16), nn.GELU(), nn.Conv2d(16, 48, 2, 2), nn.GELU(), nn.Conv2d(48, WIDTH, 1))
        nn.init.zeros_(self.marks[-1].weight)
        nn.init.zeros_(self.marks[-1].bias)

    def place(self, points):
        angles = (2 * points - 1) @ self.pe_layer.positional_encoding_gaussian_matrix * 2 * math.pi
        return torch.cat([angles.sin(), angles.cos()], -1)

    def grid(self, side):
        steps = (torch.arange(side, device=self.no_mask_embed.weight.device) + 0.5) / side
        y, x = torch.meshgrid(steps, steps, indexing="ij")
        return self.place(torch.stack([x, y], -1)).permute(2, 0, 1)[None]

    def forward(self, points, kinds, previous, painted, size):
        kinds = kinds[..., None]
        tokens = torch.where(kinds == NOT_A_POINT, self.not_a_point_embed.weight, self.place((points + 0.5) / size))
        tokens = tokens + (kinds == 0) * self.point_embeddings[0].weight + (kinds == 1) * self.point_embeddings[1].weight
        empty = (previous <= 0).flatten(1).all(1).view(-1, 1, 1, 1)
        hint = torch.where(empty, self.no_mask_embed.weight.view(1, -1, 1, 1), self.mask_downscaling(previous))
        return tokens, hint + self.marks(painted)


class SelectionDecoder(nn.Module):
    def __init__(self, hidden=2048):
        super().__init__()
        self.transformer = nn.Module()
        self.transformer.layers = nn.ModuleList(ExchangeLayer(hidden) for _ in range(2))
        self.transformer.final_attn_token_to_image = Attention(WIDTH // 2)
        self.transformer.norm_final_attn = nn.LayerNorm(WIDTH)
        self.iou_token, self.mask_tokens = nn.Embedding(1, WIDTH), nn.Embedding(GUESSES, WIDTH)
        self.output_upscaling = nn.Sequential(nn.ConvTranspose2d(WIDTH, WIDTH // 4, 2, 2), ChannelNorm(WIDTH // 4), nn.GELU(), nn.ConvTranspose2d(WIDTH // 4, WIDTH // 8, 2, 2), nn.GELU())
        self.cells = None
        self.output_hypernetworks_mlps = nn.ModuleList(Readout(WIDTH // 8) for _ in range(GUESSES))
        self.iou_prediction_head = Readout(GUESSES)
        self.skip4, self.skip8 = nn.Conv2d(64, WIDTH // 8, 1), nn.Conv2d(128, WIDTH // 4, 1)
        for skip in (self.skip4, self.skip8):
            nn.init.zeros_(skip.weight)
            nn.init.zeros_(skip.bias)

    def forward(self, reading, place, strokes, hint, real=None):
        picture, fine, medium = reading
        batch, width, height, length = picture.shape
        token_place = torch.cat([torch.cat([self.iou_token.weight, self.mask_tokens.weight])[None].expand(batch, -1, -1), strokes], 1)
        cells, cell_place = (picture + hint).flatten(2).transpose(1, 2), place.flatten(2).transpose(1, 2)
        tokens = token_place
        for number, layer in enumerate(self.transformer.layers):
            tokens, cells = layer(tokens, cells, token_place, cell_place, first=number == 0, real=real)
        tokens = self.transformer.norm_final_attn(tokens + self.transformer.final_attn_token_to_image(tokens + token_place, cells + cell_place, cells))
        widen, norm, bend, widen_again, bend_again = self.output_upscaling
        x = bend(norm(widen(cells.transpose(1, 2).view(batch, width, height, length)) + self.skip8(medium)))
        x = bend_again(widen_again(x) + self.skip4(fine))
        self.cells = x
        weights = torch.stack([readout(tokens[:, 1 + number]) for number, readout in enumerate(self.output_hypernetworks_mlps)], 1)
        return (weights @ x.flatten(2)).view(batch, GUESSES, height * 4, length * 4), self.iou_prediction_head(tokens[:, 0])


class OutlineDecoder(nn.Module):
    def __init__(self):
        super().__init__()
        self.widen, self.medium = nn.ConvTranspose2d(WIDTH, 48, 2, 2), nn.Conv2d(128, 48, 1)
        self.widen_again, self.fine = nn.ConvTranspose2d(48, 44, 2, 2), nn.Conv2d(64, 44, 1)
        self.smooth = nn.ModuleList(nn.Conv2d(44, 44, 3, padding=1) for _ in range(3))
        self.cells = nn.Conv2d(44, 16, 1)

    def forward(self, reading):
        picture, fine, medium = reading
        x = F.gelu(self.widen(picture) + self.medium(medium))
        x = F.gelu(self.widen_again(x) + self.fine(fine))
        for layer in self.smooth:
            x = F.gelu(layer(x))
        return F.pixel_shuffle(self.cells(x), 4)[:, 0]


class SelectionModel(nn.Module):
    def __init__(self, hidden=2048):
        super().__init__()
        self.image_encoder = PictureEncoder()
        self.prompt_encoder = StrokeEncoder()
        self.mask_decoder = SelectionDecoder(hidden)
        self.outline_decoder = OutlineDecoder()

    def load(self, path):
        weights = load_file(path)
        for number, layer in enumerate(self.mask_decoder.transformer.layers):
            hidden = weights[f"mask_decoder.transformer.layers.{number}.mlp.lin1.bias"].shape[0]
            layer.mlp.lin1, layer.mlp.lin2 = nn.Linear(WIDTH, hidden), nn.Linear(hidden, WIDTH)
        missing, _ = self.load_state_dict(weights, strict=False)
        unexpected = [name for name in missing if not any(added in name for added in ("skip4", "skip8", "marks", "outline_decoder"))]
        if unexpected:
            raise ValueError(f"{path} lacks {unexpected}")
        if any("outline_decoder" in name for name in missing):
            self.outline_decoder = None

    def decode(self, reading, points, kinds, previous, size, painted, padding=None):
        rows, columns = reading[0].shape[-2:]
        tokens, hint = self.prompt_encoder(points, kinds, previous, painted, size)
        real = None if padding is None else F.pad(~padding, (1 + GUESSES, 0), value=True)[:, None, None]
        return self.mask_decoder(reading, self.prompt_encoder.grid(size // CELL)[..., :rows, :columns], tokens, hint, real)

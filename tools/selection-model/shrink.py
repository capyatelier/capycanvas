import torch
from torch import nn
from torch.nn.utils import parametrize

FEW, SMALL = 2000, 20000
EMPTY, FIRST_REACH = 1e-6, 0.01
SEARCH = torch.linspace(0.45, 1, 23)


def bits_for(weight, bits):
    if weight.ndim < 2 or weight.numel() <= FEW:
        return 16
    return bits if weight.numel() > SMALL else 8


def best_scale(weight, bits):
    rows, largest = weight.flatten(1), 2 ** (bits - 1) - 1
    reach = rows.abs().amax(1, keepdim=True)
    reach = torch.where(reach < EMPTY, FIRST_REACH, reach)
    scales = [reach * share / largest for share in SEARCH.tolist()] if bits < 8 else [reach / largest]
    errors = torch.stack([((torch.round(rows / scale).clamp(-largest - 1, largest) * scale - rows) ** 2).sum(1) for scale in scales])
    return torch.stack(scales)[errors.argmin(0), torch.arange(len(rows), device=rows.device)].view(-1, *[1] * (weight.ndim - 1))


class Rounded(nn.Module):
    def __init__(self, weight, bits):
        super().__init__()
        self.largest = 2 ** (bits - 1) - 1
        self.scale = nn.Parameter(best_scale(weight.detach(), bits))
        self.calm = (weight[0].numel() * self.largest) ** -0.5

    def forward(self, weight):
        scale = self.scale.abs().clamp(min=1e-9)
        scale = scale * self.calm + (scale - scale * self.calm).detach()
        steps = (weight / scale).clamp(-self.largest - 1, self.largest)
        return (steps + (steps.round() - steps).detach()) * scale


def round_weights(model, bits):
    for module in list(model.modules()):
        if isinstance(module, (nn.Linear, nn.Conv2d, nn.ConvTranspose2d)) and (width := bits_for(module.weight, bits)) < 16:
            parametrize.register_parametrization(module, "weight", Rounded(module.weight, width))


def settled(model):
    state = {name: tensor for name, tensor in model.state_dict().items() if "parametrizations" not in name}
    for name, module in model.named_modules():
        if parametrize.is_parametrized(module, "weight"):
            state[f"{name}.weight"] = module.weight.detach()
    return state

import argparse
import json

import torch
from safetensors import safe_open
from safetensors.torch import load_file, save_file


def blended(first, second, share):
    outline = {name for name in first if name.startswith("outline_decoder.")}
    if not outline or first.keys() != second.keys() or any(not torch.equal(first[name], second[name]) for name in first.keys() - outline):
        raise ValueError("the two trainings must differ in the outline part only")
    return first | {name: (first[name].float() * (1 - share) + second[name].float() * share).to(first[name].dtype) for name in outline}


def origin(path):
    with safe_open(path, "pt") as weights:
        return weights.metadata()


if __name__ == "__main__":
    arguments = argparse.ArgumentParser()
    arguments.add_argument("first")
    arguments.add_argument("second")
    arguments.add_argument("share", type=float, help="how much of the second, from 0 to 1")
    arguments.add_argument("result")
    arguments = arguments.parse_args()
    runs = [origin(path) for path in (arguments.first, arguments.second)]
    mixed = blended(load_file(arguments.first), load_file(arguments.second), arguments.share)
    save_file(mixed, arguments.result, metadata={"license": runs[0]["license"], "share": str(arguments.share), "first": json.dumps(runs[0]), "second": json.dumps(runs[1])})

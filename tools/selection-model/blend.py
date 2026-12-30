import argparse
import json

import torch
from safetensors import safe_open
from safetensors.torch import load_file, save_file


def blended(parts, shares):
    first, *others = parts
    if any(first.keys() != other.keys() for other in others):
        raise ValueError("the trainings must have the same parts")
    if sum(shares) <= 0:
        raise ValueError("the shares must add up to more than nothing")
    moved = {name for name in first if any(not torch.equal(first[name], other[name]) for other in others)}
    return first | {name: (sum(part[name].float() * share for part, share in zip(parts, shares)) / sum(shares)).to(first[name].dtype) for name in moved}


def origin(path):
    with safe_open(path, "pt") as weights:
        return weights.metadata()


if __name__ == "__main__":
    arguments = argparse.ArgumentParser()
    arguments.add_argument("result")
    arguments.add_argument("trainings", nargs="+", help="weights and their share, such as weights/trained.safetensors:0.75")
    arguments = arguments.parse_args()
    paths, shares = zip(*((path, float(share)) for path, share in (training.rsplit(":", 1) for training in arguments.trainings)))
    origins = [origin(path) for path in paths]
    save_file(blended([load_file(path) for path in paths], shares), arguments.result, metadata={"license": origins[0]["license"], "trainings": json.dumps([{"share": share} | made for share, made in zip(shares, origins)])})

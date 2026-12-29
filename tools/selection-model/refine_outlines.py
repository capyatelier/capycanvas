import json
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import torch
from safetensors.torch import load_file

from labels import SIDE, as_answers, fine_label, side_by_side
from refiner import Refiner, refine
from teacher import Teacher, crops, on_gpu


def refine_picture(teacher, refiner, folder, chosen):
    picture = on_gpu(cv2.imread(str(folder / chosen["file"]))[..., ::-1])
    first = [np.atleast_3d(cv2.imread(str(folder / "first-outlines" / f"{outline['name']}.png"), cv2.IMREAD_UNCHANGED)) for outline in chosen["outlines"]]
    asked = [(outline["frame"], as_answers(torch.from_numpy(looks[..., 0].copy()).cuda().float())) for outline, looks in zip(chosen["outlines"], first)]
    for outline, looks, refined in zip(chosen["outlines"], first, refine(teacher, refiner, picture, asked)):
        height, width = refined.shape
        pixels = (crops(refined[None, None], [(0, 0, width, height)], SIDE)[0, 0] * 255).round().byte().cpu().numpy()
        label = side_by_side(*fine_label(looks, pixels, max(width, height)))
        cv2.imwrite(str(folder / "labels" / f"{outline['name']}.png"), label)


def main():
    folder, part, parts = Path(sys.argv[1]), *map(int, sys.argv[2:4] or (0, 1))
    (folder / "labels").mkdir(exist_ok=True)
    teacher, refiner = Teacher(), Refiner().cuda().eval()
    refiner.load_state_dict(load_file("weights/refiner.safetensors"))
    pictures = [json.loads(line) for listing in sorted(folder.glob("outlined-*.jsonl")) for line in listing.read_text().splitlines()]
    work = [chosen for chosen in pictures[part::parts] if not all((folder / "labels" / f"{outline['name']}.png").exists() for outline in chosen["outlines"])]
    started, count = time.time(), 0
    for number, chosen in enumerate(work, 1):
        refine_picture(teacher, refiner, folder, chosen)
        count += len(chosen["outlines"])
        if number % 100 == 0:
            print(f"{number} of {len(work)} pictures, {count / (time.time() - started):.1f} outlines a second", flush=True)
    print("DONE", flush=True)


if __name__ == "__main__":
    main()

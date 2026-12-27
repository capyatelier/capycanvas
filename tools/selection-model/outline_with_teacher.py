import json
import random
import sys
import zlib
from pathlib import Path

import cv2
import numpy as np
import torch
import transformers

from sources import ARTWORKS, PHOTOS, outlines, picture, records

WANTED = "person. animal. bird. fish. statue. flower. tree. vase. chair. helmet. vehicle. boat. toy. "
UNWANTED = "picture frame. paper. page. text. color chart. ruler. wall. sky."
PARTS = "head. hair. hat. hand. arm. leg. foot. wing. tail. sword. bag. cape. "
LEAST_SCORE, LEAST_STABLE, SAME = 0.8, 0.88, 0.7
SMALLEST, LARGEST = 0.02, 0.75
MOST_PER_PICTURE = 4
PART_POINTS, MOST_PARTS = 3, 5
PART_SMALLEST, PART_LARGEST = 0.02, 0.6
TEACHER = dict(pretrained_model_name_or_path="facebook/sam2.1-hiera-large", revision="665f8e2ad61cf5f53d65644ff27c8ee525124610")
FINDER = dict(pretrained_model_name_or_path="IDEA-Research/grounding-dino-base", revision="12bdfa3120f3e7ec7b434d90674b3396eccf88eb")
MEAN = torch.tensor([0.485, 0.456, 0.406]).view(1, 3, 1, 1)
STD = torch.tensor([0.229, 0.224, 0.225]).view(1, 3, 1, 1)


class Teacher:
    def __init__(self):
        self.model = transformers.Sam2Model.from_pretrained(**TEACHER).eval().cuda()

    def read(self, image):
        pixels = torch.from_numpy(cv2.resize(image, (1024, 1024), interpolation=cv2.INTER_AREA)).cuda()
        return self.model.get_image_embeddings((pixels.permute(2, 0, 1)[None].float() / 255 - MEAN.cuda()) / STD.cuda())

    def outline(self, reading, **prompt):
        result = self.model(image_embeddings=reading, multimask_output=True, **prompt)
        return result.pred_masks[0].float(), result.iou_scores[0].float()


class Finder:
    def __init__(self):
        self.processor = transformers.AutoProcessor.from_pretrained(**FINDER)
        self.model = transformers.AutoModelForZeroShotObjectDetection.from_pretrained(**FINDER).eval().cuda()

    def boxes(self, image, wanted, unwanted=""):
        inputs = self.processor(images=image, text=wanted + unwanted, return_tensors="pt").to("cuda")
        found = self.processor.post_process_grounded_object_detection(self.model(**inputs), inputs.input_ids, threshold=0.3, text_threshold=0.25, target_sizes=[image.shape[:2]])[0]
        names = found["text_labels"] if "text_labels" in found else found["labels"]
        return [box for box, name in zip(found["boxes"], names) if name and name in wanted]


def rectangle_likeness(mask):
    shapes, _ = cv2.findContours(mask.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    largest = max(shapes, key=cv2.contourArea)
    (_, sides, _) = cv2.minAreaRect(largest)
    return cv2.contourArea(largest) / max(1, sides[0] * sides[1])


def border_share(mask):
    return np.concatenate([mask[0], mask[-1], mask[:, 0], mask[:, -1]]).mean()


def same(first, second):
    return (first & second).sum() / max(1, (first | second).sum()) > SAME


def as_prompt(boxes, image):
    height, width = image.shape[:2]
    return (torch.stack(boxes) * torch.tensor([1024 / width, 1024 / height] * 2).cuda())[None]


def subjects(teacher, finder, image):
    boxes = finder.boxes(image, WANTED, UNWANTED)
    if not boxes:
        return []
    logits, scores = teacher.outline(teacher.read(image), input_boxes=as_prompt(boxes, image))
    kept = []
    for options, ratings in zip(logits, scores):
        best = int(ratings.argmax())
        soft, mask = options[best].sigmoid().cpu().numpy(), (options[best] > 0).cpu().numpy()
        stable = float((options[best] > 1).sum() / (options[best] > -1).sum().clamp(min=1))
        usable = ratings[best] > LEAST_SCORE and stable > LEAST_STABLE and SMALLEST < mask.mean() < LARGEST
        if usable and border_share(mask) < 0.2 and rectangle_likeness(mask) < 0.9 and not any(same(mask, other[1]) for other in kept):
            kept.append((soft, mask))
    kept.sort(key=lambda entry: -entry[1].mean())
    return kept[:MOST_PER_PICTURE]


def parts(teacher, finder, image, outline, rng):
    reading = teacher.read(image)
    whole = cv2.resize(outline, (256, 256), interpolation=cv2.INTER_AREA) > 127
    ys, xs = np.nonzero(cv2.erode(whole.astype(np.uint8), np.ones((5, 5), np.uint8)))
    if len(ys) < 200:
        return []
    chosen = rng.integers(len(ys), size=PART_POINTS)
    points = torch.tensor(np.stack([xs[chosen], ys[chosen]], -1) * 4 + 2, dtype=torch.float32).cuda()[None, :, None]
    logits, scores = teacher.outline(reading, input_points=points, input_labels=torch.ones(1, PART_POINTS, 1, dtype=torch.long).cuda())
    found = [(False, float(score), options) for options, score in zip(logits.flatten(0, 1), scores.flatten())]
    if boxes := finder.boxes(image, PARTS):
        logits, scores = teacher.outline(reading, input_boxes=as_prompt(boxes, image))
        found += [(True, float(score), options) for options, score in zip(logits.flatten(0, 1), scores.flatten())]
    kept = []
    for _, score, options in sorted(found, key=lambda entry: entry[:2], reverse=True):
        mask = (options > 0).cpu().numpy()
        stable = float((options > 1).sum() / (options > -1).sum().clamp(min=1))
        inside = (mask & whole).sum() / max(1, mask.sum())
        usable = score > LEAST_SCORE and stable > LEAST_STABLE and inside > 0.95 and PART_SMALLEST < mask.sum() / whole.sum() < PART_LARGEST
        if usable and not any(same(mask, other[1]) for other in kept):
            kept.append((options.sigmoid().cpu().numpy(), mask))
    return kept[:MOST_PARTS]


def agreement(teacher, reading, outline):
    small = cv2.resize(outline, (256, 256), interpolation=cv2.INTER_AREA) > 127
    ys, xs = np.nonzero(small)
    if len(ys) < 20:
        return 0.0
    box = torch.tensor([[[xs.min(), ys.min(), xs.max() + 1, ys.max() + 1]]], dtype=torch.float32).cuda() * 4
    logits, _ = teacher.outline(reading, input_boxes=box)
    human = torch.from_numpy(small).cuda()
    masks = logits[0] > 0
    return float(((masks & human).sum((1, 2)) / (masks | human).sum((1, 2)).clamp(min=1)).max())


def save(folder, file, kind, masks):
    saved = []
    for number, (soft, mask) in enumerate(masks):
        name = f"outlines/{Path(file).stem}-{kind}{number}.png"
        if not cv2.imwrite(str(folder / name), (soft * 255).astype(np.uint8)):
            sys.exit(f"Can't write {name}")
        saved.append(dict(mask=name, share=round(float(mask.mean()), 3)))
    return saved


def pictures_to_outline(folder, job):
    if job == "paintings":
        return {picture(ARTWORKS, record): [] for record in records(ARTWORKS) if record["use"] != "background"}
    if job == "photos":
        return {picture(PHOTOS, record): [outline["file"] for outline in outlines(record)] for record in records(PHOTOS)}
    entries = [json.loads(line) for record in ("paintings", "photos") if (folder / f"{record}.jsonl").exists() for line in (folder / f"{record}.jsonl").read_text().splitlines()]
    good = {entry["file"]: [outline for outline in entry["outlines"] if outline.get("agreement", 1) > 0.85] for entry in entries}
    wholes = [(file, [max(found, key=lambda outline: outline["share"])["mask"]]) for file, found in good.items() if found]
    random.Random(2).shuffle(wholes)
    return dict(wholes)


def outline(folder, job, teacher, finder):
    out = folder / f"{job}.jsonl"
    done = {json.loads(line)["file"] for line in out.read_text().splitlines()} if out.exists() else set()
    work = pictures_to_outline(folder, job)
    with out.open("a") as record:
        for file, known in work.items():
            if file in done:
                continue
            image = cv2.imread(str(folder / file))[..., ::-1].copy()
            if job == "paintings":
                found = save(folder, file, "", subjects(teacher, finder, image))
            else:
                masks = [cv2.imread(str(folder / name), cv2.IMREAD_GRAYSCALE) for name in known]
                if job == "parts":
                    found = save(folder, file, "part", parts(teacher, finder, image, masks[0], np.random.default_rng(zlib.crc32(file.encode()))))
                else:
                    reading = teacher.read(image)
                    found = [dict(mask=name, share=round(float((mask > 127).mean()), 3), agreement=round(agreement(teacher, reading, mask), 3)) for name, mask in zip(known, masks)]
            record.write(json.dumps(dict(file=file, outlines=found)) + "\n")
            record.flush()
            done.add(file)
    print(job, "done", len(done & work.keys()), "of", len(work))


@torch.inference_mode()
def main():
    folder = Path(sys.argv[1])
    (folder / "outlines").mkdir(exist_ok=True)
    teacher, finder = Teacher(), Finder()
    for job in ("paintings", "photos", "parts"):
        outline(folder, job, teacher, finder)


if __name__ == "__main__":
    main()

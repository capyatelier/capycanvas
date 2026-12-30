import json
import math
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import torch
import torch.nn.functional as F

from examples import LEAST_SHOWN
from labels import FIRST_GAP, FIRST_SIDE, as_bytes, first_label, shown_parts
from regions import closed, grown, large_pieces
from sources import may_be_a_part, training_pictures
from teacher import ANSWER, INPUT, ON, Teacher, on_gpu, overlap

VIEWS = (0.12, 0.0), (0.25, 0.05), (0.4, -0.05)
MOST_BOXES, SMALLEST_BOX, SMALLEST_ANSWER = 8, 12, 20
FITS_BOX, VIEWS_AGREE, LEAST_RATING, SAME_AS_PERSON = 0.6, 0.8, 0.7495, 0.5
POINTS_PER_SIDE, LEAST_SCORE, LEAST_STEADY, SMALLEST, LARGEST, MOST_AT_BORDER, SAME = 8, 0.8, 0.85, 0.006, 0.75, 0.3, 0.7
LARGEST_REGIONS, MOST_REGIONS = 12, 6
PAGE, INSIDE, PART, APART = 128, 0.9, 0.7, 0.02
MIDDLES, HOLDS, LARGER, MOST_OF_PAGE, ALONG_SIDE, NO_PARENT = 3, 0.88, 1.4, 0.6, 0.25, 0.01


def around(mask):
    ys, xs = torch.nonzero(mask, as_tuple=True)
    return [float(xs.min()), float(ys.min()), float(xs.max()) + 1, float(ys.max()) + 1]


def find_regions(teacher, picture, rng):
    height, width = picture.shape[-2:]
    steps = (torch.arange(POINTS_PER_SIDE).cuda() + 0.5) / POINTS_PER_SIDE * INPUT
    points = torch.stack(torch.meshgrid(steps, steps, indexing="xy"), -1).reshape(1, -1, 1, 2)
    answers, scores = teacher.answer(teacher.read(teacher.views(picture, [(0, 0, width, height)])), input_points=points, input_labels=torch.full(points.shape[:3], ON).cuda())
    answers, scores = answers[0].flatten(0, 1), scores[0].flatten()
    masks = answers > 0
    share, steady = masks.float().mean((1, 2)), (answers > 1).sum((1, 2)) / (answers > -1).sum((1, 2)).clamp(min=1)
    at_border = torch.cat([masks[:, 0], masks[:, -1], masks[:, :, 0], masks[:, :, -1]], 1).float().mean(1)
    usable = torch.nonzero((scores > LEAST_SCORE) & (steady > LEAST_STEADY) & (share > SMALLEST) & (share < LARGEST) & (at_border < MOST_AT_BORDER))[:, 0]
    masks = masks[usable[scores[usable].argsort(descending=True)]]
    flat = masks.flatten(1).float()
    shared, sizes = flat @ flat.T, flat.sum(1)
    alike = (shared / (sizes[:, None] + sizes[None] - shared).clamp(min=1)).cpu().numpy()
    kept = []
    for number in range(len(masks)):
        if all(alike[number, other] < SAME for other in kept):
            kept.append(number)
    boxes = [[at / ANSWER for at in around(masks[number])] for number in sorted(kept, key=lambda number: -float(sizes[number]))[:LARGEST_REGIONS]]
    if len(boxes) <= MOST_REGIONS:
        return boxes
    return [boxes[number] for number in sorted(rng.choice(len(boxes), MOST_REGIONS, replace=False))]


def view_around(box, page, margin, shift):
    left, top, right, bottom = box
    longest = max(right - left, bottom - top)
    low = [max(0, min(round(at - margin * longest + shift * longest), int(at))) for at in (left, top)]
    high = [min(length, max(round(at + margin * longest + shift * longest), math.ceil(at))) for at, length in zip((right, bottom), page)]
    return [*low, *high]


def within(box, view, side):
    return [(at - view[place % 2]) / (view[2 + place % 2] - view[place % 2]) * side for place, at in enumerate(box)]


def fits(mask, box):
    if mask.sum() < SMALLEST_ANSWER:
        return 0.0
    own = around(mask)
    shared = max(0, min(own[2], box[2]) - max(own[0], box[0])) * max(0, min(own[3], box[3]) - max(own[1], box[1]))
    return shared / max(1e-6, (own[2] - own[0]) * (own[3] - own[1]) + (box[2] - box[0]) * (box[3] - box[1]) - shared)


def seen_from(view, other, answers):
    x, y = (((torch.arange(ANSWER).cuda() + 0.5) / ANSWER * (view[2 + axis] - view[axis]) + view[axis] - other[axis]) / (other[2 + axis] - other[axis]) * 2 - 1 for axis in (0, 1))
    y, x = torch.meshgrid(y, x, indexing="ij")
    return F.grid_sample(answers[None], torch.stack([x, y], -1)[None], align_corners=False, padding_mode="border")[0]


def agreeing_answers(box, views, answers, ratings):
    fitting = [fits(mask, within(box, views[0], ANSWER)) > FITS_BOX for mask in answers[0] > 0]
    if not any(fitting):
        return None
    best = max((number for number in range(len(fitting)) if fitting[number]), key=lambda number: float(ratings[0, number]))
    if ratings[0, best] < LEAST_RATING:
        return None
    chosen = [answers[0, best]]
    for view, others in zip(views[1:], answers[1:]):
        others = seen_from(views[0], view, others)
        alike = overlap(others > 0, chosen[0] > 0)
        if alike.max() < VIEWS_AGREE:
            return None
        chosen.append(others[alike.argmax()])
    return as_bytes(torch.stack(chosen, -1)).cpu().numpy()


def first_outlines(teacher, picture, boxes, looks):
    page = picture.shape[-1], picture.shape[-2]
    boxes = [[at * page[place % 2] for place, at in enumerate(box)] for box in boxes[:MOST_BOXES]]
    asked = {number: box for number, box in enumerate(boxes) if min(box[2] - box[0], box[3] - box[1]) >= SMALLEST_BOX}
    if not asked:
        return []
    views = {number: [view_around(box, page, *view) for view in VIEWS[:looks]] for number, box in asked.items()}
    prompts = torch.tensor([[within(box, view, INPUT)] for number, box in asked.items() for view in views[number]]).cuda()
    answers, ratings = teacher.answer(teacher.read(teacher.views(picture, [view for group in views.values() for view in group])), input_boxes=prompts)
    found = [agreeing_answers(asked[number], views[number], *group) for number, *group in zip(asked, answers[:, 0].split(looks), ratings[:, 0].split(looks))]
    return [(number, views[number][0], pixels) for number, pixels in zip(asked, found) if pixels is not None]


def on_page(subject, frame, page):
    left, top, right, bottom = (at / page[place % 2] * PAGE for place, at in enumerate(frame))
    small = cv2.resize(subject.astype(np.float32), (max(1, round((frame[2] - frame[0]) / page[0] * PAGE)), max(1, round((frame[3] - frame[1]) / page[1] * PAGE))), interpolation=cv2.INTER_AREA) > 0.5
    placed = np.zeros((PAGE, PAGE), bool)
    room = placed[round(top) :, round(left) :]
    height, width = np.minimum(small.shape, room.shape)
    room[:height, :width] = small[:height, :width]
    return placed


def shown(looks, frame, person):
    subject, trusted = first_label(looks)
    if person is not None:
        x, y, right, bottom = frame
        person = cv2.resize(person[y:bottom, x:right], (FIRST_SIDE, FIRST_SIDE), interpolation=cv2.INTER_AREA) > 127
        if (person & subject).sum() / max(1, (person | subject).sum()) < SAME_AS_PERSON:
            return None
        lost = large_pieces(shown_parts(person)["thin"] & ~subject & ~closed(subject, FIRST_GAP))
        trusted[grown(lost, 3)] = 0
    shares = {name: large_pieces(part & (trusted > 0.5)).sum() / subject.sum() for name, part in shown_parts(subject).items()}
    return subject, [name for name, share in shares.items() if round(float(share), 4) > LEAST_SHOWN[name]]


def relate(outlines, areas):
    for outline, area in zip(outlines, areas):
        shared, sizes = [(other & area).sum() for other in areas], [other.sum() for other in areas]
        wholes = [number for number, size in enumerate(sizes) if shared[number] > INSIDE * area.sum() and area.sum() < PART * size]
        outline["whole"] = outlines[max(wholes, key=lambda number: sizes[number])]["name"] if wholes else None
        outline["beside"] = [other["name"] for number, other in enumerate(outlines) if other is not outline and shared[number] < APART * max(1, min(sizes[number], area.sum()))]


def middles(area):
    depth, y, x = cv2.distanceTransform(np.pad(area, 1).astype(np.uint8), cv2.DIST_L2, 5)[1:-1, 1:-1], *np.ogrid[: area.shape[0], : area.shape[1]]
    places = []
    for _ in range(MIDDLES):
        at = np.unravel_index(depth.argmax(), depth.shape)
        places.append(((at[1] + 0.5) / area.shape[1], (at[0] + 0.5) / area.shape[0]))
        left = np.where(np.hypot(y - at[0], x - at[1]) < max(2, 0.45 * math.sqrt(area.sum())), 0, depth)
        depth = left if left.any() else depth
    return places


def stand_alone(teacher, reading, areas):
    areas = [cv2.resize(area.astype(np.uint8), (ANSWER, ANSWER), interpolation=cv2.INTER_NEAREST) > 0 for area in areas]
    points = torch.tensor([place for area in areas for place in middles(area)], dtype=torch.float32).cuda()[None, :, None] * INPUT
    answers, ratings = teacher.answer(reading, input_points=points, input_labels=torch.full(points.shape[:3], ON).cuda())
    answers, ratings = answers[0].view(len(areas), -1, ANSWER, ANSWER), ratings[0].view(len(areas), -1)
    own, found = torch.from_numpy(np.stack(areas)).cuda()[:, None], answers > 0
    size, own_size = found.sum((-1, -2)), own.sum((-1, -2))
    sides = torch.stack([found[..., 0, :], found[..., -1, :], found[..., 0], found[..., -1]]).float().mean(-1) > ALONG_SIDE
    parent = ((found & own).sum((-1, -2)) > HOLDS * own_size) & (size > LARGER * own_size) & (size < MOST_OF_PAGE * ANSWER**2) & (sides.sum(0) < 2)
    steady = (answers > 1).sum((-1, -2)) / (answers > -1).sum((-1, -2)).clamp(min=1)
    return ((ratings * steady * parent).amax(1) < NO_PARENT).tolist()


def outline_picture(teacher, folder, chosen, persons_boxes):
    image = cv2.imread(str(folder / chosen["file"]))[..., ::-1]
    page, picture = image.shape[1::-1], on_gpu(image)
    boxes = chosen["boxes"] or [persons_boxes[file] for file in chosen["outlines"]] or find_regions(teacher, picture, np.random.default_rng(int(chosen["id"][:8], 16)))
    outlines, areas = [], []
    for number, frame, looks in first_outlines(teacher, picture, boxes, chosen["looks"]):
        person = cv2.imread(str(folder / chosen["outlines"][number]), cv2.IMREAD_GRAYSCALE) if chosen["outlines"] else None
        if (seen := shown(looks, frame, person)) is None:
            continue
        subject, shows = seen
        outlines.append(dict(name=f"{chosen['id']}-{number}", frame=frame, shows=shows, unsure=may_be_a_part(chosen, number)))
        areas.append(on_page(subject, frame, page))
        cv2.imwrite(str(folder / "first-outlines" / f"{outlines[-1]['name']}.png"), looks)
    relate(outlines, areas)
    if outlines and chosen["boxes"] is None and not chosen["outlines"]:
        whole_page = teacher.read(teacher.views(picture, [(0, 0, *page)]))
        for outline, alone in zip(outlines, stand_alone(teacher, whole_page, areas)):
            outline["unsure"] = not alone
    return dict(file=chosen["file"], look=chosen["look"], outlines=outlines)


def main():
    folder, part, parts = Path(sys.argv[1]), *map(int, sys.argv[2:4] or (0, 1))
    (folder / "first-outlines").mkdir(exist_ok=True)
    persons_boxes = json.loads((folder / "openimages" / "boxes.json").read_text())
    listing, teacher = folder / f"outlined-{part}.jsonl", Teacher()
    done = {json.loads(line)["file"] for line in listing.read_text().splitlines()} if listing.exists() else set()
    work, started = [chosen for chosen in training_pictures()[part::parts] if chosen["file"] not in done], time.time()
    with listing.open("a") as list_file:
        for number, chosen in enumerate(work, 1):
            list_file.write(json.dumps(outline_picture(teacher, folder, chosen, persons_boxes)) + "\n")
            list_file.flush()
            if number % 500 == 0:
                print(f"{number} of {len(work)} pictures, {number / (time.time() - started):.1f} a second", flush=True)
    print("DONE", flush=True)


if __name__ == "__main__":
    main()

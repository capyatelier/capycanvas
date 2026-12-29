import cv2
import numpy as np

from regions import Pieces, closed, gaps, grown, large_pieces, narrow_parts, opened

ANSWER_SCALE, ANSWER_LIMIT = 15.9, 8
FIRST_SIDE, SIDE = 256, 512
FIRST_GAP, FIRST_TIP, GAP = 9, 7, 18
CERTAIN = 0.95
FIRST_DOUBT, DOUBT = (0.2, 8), (0.3, 32)
FIRM, VERY_FIRM, MORE_WHEN_FIRM = 0.5, 0.8, 9
OPEN_FOR_TEACHER, SMALLEST_FILLED = 0.3, 12


def as_bytes(answers):
    return (answers.clamp(-ANSWER_LIMIT, ANSWER_LIMIT) * ANSWER_SCALE + 127.5).round().byte()


def as_answers(pixels):
    return (pixels - 127.5) / ANSWER_SCALE


def likely(looks):
    chances = 1 / (1 + np.exp(-as_answers(looks.astype(np.float32))))
    return np.median(chances, -1), 1 - (chances.max(-1) - chances.min(-1)), chances


def unclear_gaps(target, reach, most_likely, smallest):
    pieces = Pieces(gaps(target > 0.5, reach))
    return pieces.where((pieces.mean(target) > most_likely) & (pieces.sizes >= smallest))


def between(layer, low, high):
    return (layer > low) & (layer < high)


def first_label(looks):
    target, trusted, chances = likely(looks)
    target[(chances >= CERTAIN).all(-1)], target[(chances <= 1 - CERTAIN).all(-1)] = 1, 0
    unsure = opened(between(cv2.GaussianBlur(target, (0, 0), 1.2), 0.25, 0.75), 2)
    trusted[grown(unsure, 1) | grown(unclear_gaps(target, FIRST_GAP, *FIRST_DOUBT), 1)] = 0
    return target > 0.5, trusted


def shown_parts(subject):
    parts = narrow_parts(opened(closed(subject, 1), 1), FIRST_GAP, FIRST_TIP)
    return {name: large_pieces(part) for name, part in parts.items()}


def distance_to_line(area):
    inner, outer = (cv2.distanceTransform(part.astype(np.uint8), cv2.DIST_L2, 5) for part in (area, ~area))
    return np.where(area, inner, outer)


def enlarged(layer):
    return cv2.resize(layer.astype(np.float32), (SIDE, SIDE), interpolation=cv2.INTER_LINEAR)


def fine_label(looks, refined, longest):
    cell = max(1.0, SIDE / longest)
    beside_line, slim, soft = round(8 + 2 * cell), round(5 + 2 * cell), round(3 + cell)
    teacher, agreed = (enlarged(layer) for layer in likely(looks)[:2])
    refined = refined.astype(np.float32) / 255
    drawn, redrawn, firmness = teacher > 0.5, refined > 0.5, np.abs(refined - 0.5) * 2
    changed = drawn != redrawn

    far = Pieces(changed & (distance_to_line(drawn) > beside_line))
    firm, width = far.mean(firmness), far.most(cv2.distanceTransform(changed.astype(np.uint8), cv2.DIST_L2, 5))
    is_slim = width <= np.where(firm > VERY_FIRM, slim + MORE_WHEN_FIRM, slim)
    refused, disputed = far.where(~((firm > FIRM) & is_slim)), far.where((firm > FIRM) & ~is_slim)
    filled = Pieces(changed & redrawn & gaps(drawn, GAP))
    filled = filled.where((filled.mean(teacher) < OPEN_FOR_TEACHER) & (filled.sizes >= SMALLEST_FILLED))
    hazy = grown(opened(np.abs(refined - 0.5) < 0.35, soft), soft)
    keeps_teacher = grown(grown(refused, beside_line + 2) | filled | hazy, 2)

    target, trusted = np.where(keeps_teacher, teacher, refined), np.where(keeps_teacher, agreed, 1).astype(np.float32)
    blurred = opened(between(target, 0.25, 0.75), soft)
    trusted[grown(disputed, 3) | grown(unclear_gaps(target, GAP, *DOUBT), 2) | grown(blurred, 3)] = 0
    return target, trusted


def side_by_side(target, trusted):
    return np.round(np.hstack([target, trusted]) * 255).astype(np.uint8)

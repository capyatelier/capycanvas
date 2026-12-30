from functools import cache
from pathlib import Path

import cv2
import numpy as np

PAINTINGS = Path(__file__).resolve().parents[2] / "assets/starter-drawings"
SIDE, SMALL, ALIKE = 700, 24, 0.9
CORNERS, CLOSER, FEWEST_SHARED = 1500, 0.78, 30


def as_seen(image):
    scale = min(1, SIDE / max(image.shape))
    image = cv2.resize(image, None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA)
    small = cv2.resize(image, (SMALL, SMALL), interpolation=cv2.INTER_AREA).astype(np.float32)
    small -= small.mean()
    return small / (np.linalg.norm(small) + 1e-6), *cv2.ORB_create(CORNERS).detectAndCompute(image, None)


@cache
def paintings():
    return [as_seen(cv2.imread(str(file), cv2.IMREAD_GRAYSCALE)) for file in sorted(PAINTINGS.glob("*.webp"))]


def shows_default_painting(file):
    image = cv2.imread(str(file), cv2.IMREAD_GRAYSCALE)
    if image is None:
        return False
    small, places, looks = as_seen(image)
    for known, known_places, known_looks in paintings():
        if (small * known).sum() > ALIKE:
            return True
        pairs = [] if looks is None else cv2.BFMatcher(cv2.NORM_HAMMING).knnMatch(looks, known_looks, k=2)
        shared = [pair[0] for pair in pairs if len(pair) == 2 and pair[0].distance < CLOSER * pair[1].distance]
        if len(shared) >= FEWEST_SHARED:
            here, there = (np.float32([place[at].pt for at in order]) for place, order in ((places, [pair.queryIdx for pair in shared]), (known_places, [pair.trainIdx for pair in shared])))
            if cv2.findHomography(here, there, cv2.RANSAC, 5)[1].sum() >= FEWEST_SHARED:
                return True
    return False

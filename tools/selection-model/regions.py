import cv2
import numpy as np

from edge import disc

SMALLEST_PIECE = 40


def changed_by(operation, area, radius):
    around = np.pad(area.astype(np.uint8), radius, "edge")
    return cv2.morphologyEx(around, operation, disc(radius))[radius:-radius, radius:-radius] > 0


def closed(area, radius):
    return changed_by(cv2.MORPH_CLOSE, area, radius)


def opened(area, radius):
    return changed_by(cv2.MORPH_OPEN, area, radius)


def grown(area, radius):
    return cv2.dilate(area.astype(np.uint8), disc(radius)) > 0


def closed_pockets(area):
    _, labels = cv2.connectedComponents((~area).astype(np.uint8), connectivity=4)
    outside = np.unique(np.concatenate([labels[0], labels[-1], labels[:, 0], labels[:, -1]]))
    return ~area & ~np.isin(labels, outside)


def narrow_parts(area, gap_reach, tip_reach):
    pocket = closed_pockets(area)
    return {"open gap": closed(area, gap_reach) & ~area & ~pocket, "closed pocket": pocket, "thin": area & ~opened(area, tip_reach)}


def gaps(area, reach):
    return closed(area, reach) & ~area | closed_pockets(area)


class Pieces:
    def __init__(self, area):
        count, self.labels = cv2.connectedComponents(area.astype(np.uint8), connectivity=8)
        self.sizes = np.maximum(np.bincount(self.labels.ravel(), minlength=count), 1)

    def mean(self, layer):
        return np.bincount(self.labels.ravel(), layer.ravel().astype(np.float64), minlength=len(self.sizes)) / self.sizes

    def most(self, layer):
        most = np.zeros(len(self.sizes))
        np.maximum.at(most, self.labels.ravel(), layer.ravel())
        return most

    def where(self, chosen):
        chosen[0] = False
        return chosen[self.labels]


def large_pieces(area, smallest=SMALLEST_PIECE):
    _, labels, boxes, _ = cv2.connectedComponentsWithStats(area.astype(np.uint8), connectivity=4)
    kept = boxes[:, cv2.CC_STAT_AREA] >= smallest
    kept[0] = False
    return kept[labels]

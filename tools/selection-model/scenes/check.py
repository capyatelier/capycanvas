import json, os, sys, cv2, numpy as np, torch

HERE = os.path.dirname(os.path.abspath(__file__)) + '/'
ASSETS = os.path.abspath(HERE + '../../../assets/starter-drawings') + '/'
torch.set_num_threads(1)
cv2.setNumThreads(1)
BRUSH = dict(small=8, medium=20)
SPILL = 0.08


def disk(r):
    return cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * r + 1,) * 2)


def layer(shape, points, grow=0):
    a = np.zeros(shape, np.uint8)
    cv2.fillPoly(a, [np.array(points, np.int32)], 1)
    return (cv2.dilate(a, disk(grow)) if grow > 0 else cv2.erode(a, disk(-grow), borderValue=1) if grow < 0 else a) > 0


def zones(image, scene, item):
    shape, lines = image.shape[:2], scene['outlines']
    slack = 2 if item.get('thin') or item['need'] <= 0.75 else 8
    core = layer(shape, lines[item['core']], -slack)
    if core.sum() < 60:
        core = layer(shape, lines[item['core']])
    for name in item.get('over', []):
        core &= ~layer(shape, lines[name], 6)
    if item.get('dark'):
        core = layer(shape, lines[item['core']], 4) & (image.max(2) < 120)
    if 'avoid' in item:
        avoid = np.any([layer(shape, lines[n], -8) for n in item['avoid']], 0)
    else:
        avoid = ~np.any([layer(shape, lines[n], 16) for n in [item['core'], item['own'], *item.get('free', [])]], 0)
    return core, avoid & ~core


def gestures(core, rng, thin, next_stroke_fn, stroke_cls):
    depth = cv2.distanceTransform(np.pad(core.astype(np.uint8), 1), cv2.DIST_L2, 5)[1:-1, 1:-1]

    def spot(r):
        ys, xs = np.nonzero(depth >= min(r + 2, 0.85 * depth.max()))
        k = rng.integers(len(ys))
        return float(xs[k]), float(ys[k])

    def short(r):
        best = [spot(r)]
        for _ in range(24):
            at, turn, path = spot(r), rng.uniform(0, 2 * np.pi), []
            x, y = at
            for _ in range(int(rng.uniform(4, 9) * 3)):
                if not (0 <= round(y) < core.shape[0] and 0 <= round(x) < core.shape[1] and core[round(y), round(x)]):
                    break
                path.append((x, y))
                x += np.cos(turn) * r / 3
                y += np.sin(turn) * r / 3
                turn += rng.normal(0, 0.1)
            if len(path) > len(best):
                best = path
            if len(best) >= 12:
                break
        return best

    fit = lambda r: float(min(r, max(2.0, depth.max() + (3 if thin else 0))))
    for size in ('small', 'small', 'medium'):
        r = fit(BRUSH[size])
        yield size + ' dab', stroke_cls(np.array([spot(r)], np.float32), r, True)
    for size in ('small', 'small', 'medium'):
        r = fit(BRUSH[size])
        yield size + ' stroke', stroke_cls(np.array(short(r), np.float32), r, True)
    long = next_stroke_fn(np.zeros_like(core), core, np.zeros_like(core), rng, 0.5)
    yield 'long stroke', stroke_cls(long.path, float(min(long.radius, 45)), True) if long else stroke_cls(np.array([spot(4)], np.float32), 4.0, True)


def judge(sel, core, avoid):
    return float((sel & core).sum() / core.sum()), float((sel & avoid).sum() / core.sum())


def wand(image, stroke):
    x, y = np.round(stroke.path[0]).astype(int)
    mask = np.zeros((image.shape[0] + 2, image.shape[1] + 2), np.uint8)
    cv2.floodFill(image.copy(), mask, (int(x), int(y)), 0, (25,) * 3, (25,) * 3, 4 | cv2.FLOODFILL_MASK_ONLY | cv2.FLOODFILL_FIXED_RANGE | 255 << 8)
    return mask[1:-1, 1:-1] > 0


def load_image(name):
    for root in (ASSETS, HERE):
        path = root + name + '.webp'
        if os.path.exists(path):
            return np.ascontiguousarray(cv2.imread(path)[..., ::-1])
    raise FileNotFoundError(name + '.webp')


def write_gestures():
    sys.path.insert(0, os.path.abspath(HERE + '..'))
    from strokes import Stroke, next_stroke

    scenes, out = json.load(open(HERE + 'scenes.json')), {}
    for name, scene in scenes.items():
        image = load_image(name)
        out[name] = {}
        for k, (label, item) in enumerate(scene['objects'].items()):
            core, avoid = zones(image, scene, item)
            good = lambda c, p: c >= item['need'] and p <= SPILL
            entries = []
            for kind, stroke in gestures(core, np.random.default_rng([k, 7]), item.get('thin', False), next_stroke, Stroke):
                w = judge(wand(image, stroke), core, avoid)
                entries.append(dict(
                    kind=kind,
                    radius=round(float(stroke.radius), 4),
                    points=[[round(float(x), 2), round(float(y), 2)] for x, y in stroke.path.tolist()],
                    wand_passed=bool(good(*w)),
                ))
            out[name][label] = entries
    json.dump(out, open(HERE + 'gestures.json', 'w'))


def main():
    if sys.argv[1:] == ['--write-gestures']:
        write_gestures()
        return
    if len(sys.argv) == 6:
        shard, shards, repo, weights, tag = int(sys.argv[1]), int(sys.argv[2]), *sys.argv[3:6]
    else:
        shard, shards, weights, tag = int(sys.argv[1]), int(sys.argv[2]), *sys.argv[3:5]
        repo = os.path.abspath(HERE + '..')
    sys.path.insert(0, repo)
    os.nice(8)
    import model as M
    import selecting as S
    from strokes import Stroke, next_stroke

    scenes, rows, model = json.load(open(HERE + 'scenes.json')), [], M.SelectionModel()
    saved = json.load(open(HERE + 'gestures.json')) if os.path.exists(HERE + 'gestures.json') else None
    model.load(weights)
    model.eval()
    n = -1
    os.makedirs(HERE + 'out', exist_ok=True)
    for name, scene in scenes.items():
        image = None
        for k, (label, item) in enumerate(scene['objects'].items()):
            n += 1
            if n % shards != shard:
                continue
            if image is None:
                image = load_image(name)
            core, avoid = zones(image, scene, item)
            if saved is not None:
                items = [(g['kind'], Stroke(np.array(g['points'], np.float32), float(g['radius']), True)) for g in saved[name][label]]
            else:
                items = list(gestures(core, np.random.default_rng([k, 7]), item.get('thin', False), next_stroke, Stroke))
            for g, (kind, stroke) in enumerate(items):
                w = judge(wand(image, stroke), core, avoid)
                s = S.PaintedSelection(model, image)
                steps = []
                good = lambda c, p: c >= item['need'] and p <= SPILL
                for turn in range(3):
                    s.paint(stroke)
                    sel = s.coverage > 0.5
                    steps.append(judge(sel, core, avoid))
                    if turn == 0:
                        first = sel
                    if good(*steps[-1]):
                        break
                    stroke = next_stroke(sel, (sel & ~avoid) | core, np.zeros_like(core), np.random.default_rng([k, g, turn]), 0.4)
                    if stroke is None:
                        break
                rows.append(dict(
                    scene=name, object=label, gesture=kind, need=item['need'], steps=steps,
                    passed=bool(good(*steps[0])), later=bool(good(*steps[-1])), wand=w, wand_passed=bool(good(*w)),
                ))
                if g in (0, 3, 6):
                    np.save(HERE + f'out/{tag}-{n}-{g}.npy', np.packbits(first))
    json.dump(rows, open(HERE + f'out/{tag}-{shard}.json', 'w'))


if __name__ == '__main__':
    main()

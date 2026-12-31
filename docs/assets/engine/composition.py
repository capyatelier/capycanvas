import math
import numpy as np
from kit import Svg

CELL = 256


def curve_between(x1, y1, x2, y2, bend=34):
    start = max(x1, x2 - bend)
    middle = (start + x2) / 2
    return f'M{x1:.1f} {y1:.1f}H{start:.1f}C{middle:.1f} {y1:.1f} {middle:.1f} {y2:.1f} {x2:.1f} {y2:.1f}'


def evaluation_order():
    s = Svg(880, 300, 'A layer stack as an expression',
            'Seven layers become a tree. A clipped layer joins its masked base first, plain Normal layers are paired, Multiply takes everything below it, and the top layer goes over the result.')
    s.rect(0, 0, 880, 300)
    s.head(20, 32, 'Layers')
    s.head(300, 32, 'Expression')
    rows = (('A', ''), ('B', 'Multiply'), ('C', 'Clipped'), ('D', 'Mask'), ('E', ''), ('F', ''), ('G', ''))
    pitch, height, right = 34, 28, 240
    centers = {}
    for index, (name, note) in enumerate(rows):
        y = 50 + index * pitch
        indent = 24 if note == 'Clipped' else 0
        s.rect(20 + indent, y, right - 20 - indent, height, 'well', 9)
        s.math(34 + indent, y + 20, f'*{name}*', 16)
        s.text(right - 14, y + 19, note, 14, 'soft', anchor='end')
        centers[name] = y + height / 2
    nodes = {}

    def node(name, column, label, front, back, tone):
        width = 82 if len(label) > 5 else 56
        children = [centers[child] if child in centers else nodes[child][1] for child in (front, back) if child]
        y = sum(children) / len(children)
        nodes[name] = (column + width, y)
        for child in (front, back):
            if child:
                x1, y1 = (right + 6, centers[child]) if child in centers else (nodes[child][0], nodes[child][1])
                s.path(curve_between(x1, y1, column, y), 'mid', width=2)
        s.badge(column, y - 13, width, label, tone)

    node('masked', 290, 'mask', 'D', None, 'select')
    node('run', 380, 'clip', 'C', 'masked', 'select')
    node('upper', 470, 'over', 'run', 'E', 'well')
    node('lower', 470, 'over', 'F', 'G', 'well')
    node('plain', 560, 'over', 'upper', 'lower', 'well')
    node('mixed', 650, 'Multiply', 'B', 'plain', 'select')
    node('root', 762, 'over', 'A', 'mixed', 'well')
    x, y = nodes['root']
    s.path(f'M{x:.1f} {y:.1f}H{x + 12:.1f}', 'mid', width=2)
    s.rect(x + 12, y - 15, 30, 30, 'accent', 8)
    s.save('composition-order.svg')


def working_halves():
    s = Svg(880, 316, 'Two halves around the working layer',
            'Thirty-two layers become an image of everything above the working layer and one of everything below. A stroke blends the three in the cells it touches, inside the rectangle that changed.')
    s.rect(0, 0, 416, 316)
    s.rect(440, 0, 440, 316)
    s.head(20, 32, 'Stack')
    s.head(460, 32, 'Stroke')
    layers, active, top, pitch, bars, size, tile = 32, 16, 52, 7.6, 84, 60, 180
    for index in range(layers):
        s.rect(20, top + index * pitch, bars, 5.6, 'hot' if index == active else 'mid', 2.8)
    middle = top + active * pitch + 2.8
    end = top + (layers - 1) * pitch + 5.6
    halves = (('above', top, top + (active - 1) * pitch + 5.6, top), ('below', top + (active + 1) * pitch, end, end - size))
    for name, first, last, y in halves:
        s.shape(((28 + bars, first), (tile - 8, y), (tile - 8, y + size), (28 + bars, last)), 'select', 6)
        s.rect(tile, y, size, size, 'accent', 12)
        s.text(tile + size / 2, y + size / 2 + 5, name, 14, 'on', 600, 'middle')
    s.path(f'M{28 + bars} {middle:.1f}H{tile - 8}', 'hot', width=2)
    s.rect(tile, middle - size / 2, size, size, 'warm', 12)
    s.path(f'M{tile + 14} {middle + 14:.1f}C{tile + 24} {middle - 26:.1f} {tile + 34} {middle + 24:.1f} {tile + 46} {middle - 12:.1f}', 'hot', width=7)
    above, below, inner, outer = top + size / 2, end - size / 2, 268, 346
    low = (middle + below) / 2
    high = (above + low) / 2
    for x1, y1, x2, y2 in ((tile + size + 6, middle, inner, low), (tile + size + 6, below, inner, low),
                           (tile + size + 6, above, outer, high), (inner + 50, low, outer, high)):
        s.path(curve_between(x1, y1, x2, y2, 28), 'mid')
    s.badge(inner, low - 13, 50, 'over')
    s.badge(outer, high - 13, 50, 'over')

    across, down, span, left, upper = 5, 3, 80, 460, 54
    scale = span / CELL
    time = np.linspace(0, 1, 400)
    path_x = CELL * (0.3 + 3.95 * time)
    path_y = CELL * (1.95 - 1.05 * time + 0.62 * np.sin(time * 6.1))
    radius = 26
    touched = {(int((x + dx) // CELL), int((y + dy) // CELL)) for x, y in zip(path_x, path_y)
               for dx in (-radius, radius) for dy in (-radius, radius)}
    for row in range(down):
        for column in range(across):
            s.rect(left + column * span + 2, upper + row * span + 2, span - 4, span - 4, 'select' if (column, row) in touched else 'well', 9)
    points = [(left + x * scale, upper + y * scale) for x, y in zip(path_x, path_y)]
    recent = 330
    trace = lambda part: 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in part)
    s.path(trace(points[:recent + 1]), 'mid', width=2 * radius * scale)
    edges = [(path[recent:].min() - radius, path[recent:].max() + radius) for path in (path_x, path_y)]
    for row in range(down):
        for column in range(across):
            (x0, x1), (y0, y1) = [(max(low_edge, index * CELL), min(high_edge, (index + 1) * CELL))
                                  for (low_edge, high_edge), index in zip(edges, (column, row))]
            if x1 > x0 and y1 > y0:
                s.rect(left + x0 * scale + 1, upper + y0 * scale + 1, (x1 - x0) * scale - 2, (y1 - y0) * scale - 2, 'warm', 4)
    s.path(trace(points[recent:]), 'hot', width=2 * radius * scale)
    s.save('composition-halves.svg')


def page_names():
    s = Svg(880, 208, 'What a changed tile reaches',
            'A changed tile renames its ancestors in a quadtree. A blurred page covers one quadtree node and reads a ring of tiles around it. The changed tile is in the ring.')
    s.rect(0, 0, 584, 208)
    s.rect(608, 0, 272, 208)
    s.head(20, 32, 'Tile names')
    s.head(628, 32, 'Blurred page')
    changed, tiles, side = (4, 3), 8, 104
    gap = (544 - 4 * side) / 3
    for level in range(4):
        count = tiles >> level
        x, y, step = 20 + level * (side + gap), 52, side / count
        for row in range(count):
            for column in range(count):
                hit = (column, row) == (changed[0] >> level, changed[1] >> level)
                s.rect(x + column * step + 1, y + row * step + 1, step - 2, step - 2, 'hot' if hit else 'pale', (3, 5, 9, 12)[level])
        s.text(x + side / 2, y + side + 24, 'tile' if level == 0 else f'{1 << level} × {1 << level}', 14, 'soft', anchor='middle')
        if level < 3:
            s.arrow(f'M{x + side + 10} {y + side / 2}H{x + side + gap - 10}', 'hot')
    side, x, y = 136, 676, 52
    step = side / tiles
    page, reach = (2, 4), (1, 5)
    for row in range(tiles):
        for column in range(tiles):
            if all(page[0] <= value < page[1] for value in (column, row)):
                continue
            read = all(reach[0] <= value < reach[1] for value in (column, row))
            tone = 'hot' if (column, row) == changed else 'select' if read else 'pale'
            s.rect(x + column * step + 1, y + row * step + 1, step - 2, step - 2, tone, 4)
    s.rect(x + page[0] * step + 1, y + page[0] * step + 1, 2 * step - 2, 2 * step - 2, 'accent', 6)
    s.save('composition-names.svg')


def shares(s, x, y, w, h, parts, r=8):
    position = x
    for share, tone in parts:
        width = share * w
        s.rect(position + 1, y, width - 2, h, tone, r)
        position += width


def view_level():
    s = Svg(880, 300, 'Reducing before blending',
            'The level keeps one to two texels per screen pixel. In a texel whose left half is orange under blue, blending first leaves half blue and half gray, and reducing first lets a quarter of the orange through.')
    s.rect(0, 0, 404, 300)
    s.rect(428, 0, 452, 300)
    s.head(20, 32, 'Level', 'texels per pixel')
    s.head(448, 32, 'One texel', '2 × 2 pixels')
    left, right, base, top = 52, 360, 232, 76
    octave = (right - left) / 4
    height = lambda value: base - (value - 1) * (base - top)
    for index in range(4):
        start = left + index * octave
        s.rect(start + .8 * octave, top, .2 * octave, base - top, 'select', 4)
        samples = np.linspace(0, 1, 30)
        s.path('M' + 'L'.join(f'{start + value * octave:.1f} {height(2 ** value):.1f}' for value in samples), 'accent', width=2.5)
        s.label(start + octave / 2, base + 50, str(index), 'middle')
    s.path(f'M{left} {base}H{right}', 'mid', width=1.5)
    for index, zoom in enumerate(('100%', '50%', '25%', '12.5%', '6.25%')):
        s.text(left + index * octave, base + 21, zoom, 14, 'soft', anchor='middle')
    for value in (1, 2):
        s.text(left - 14, height(value) + 5, str(value), 14, 'soft', anchor='end')

    coverage = np.array([1., 0., 1., 0.])
    hidden = np.array([1., 0., 1., 0.])
    exact = {'accent': coverage.mean(), 'hot': ((1 - coverage) * hidden).mean(), 'mid': ((1 - coverage) * (1 - hidden)).mean()}
    alpha = coverage.mean()
    reduced = {'accent': alpha, 'hot': (1 - alpha) * hidden.mean(), 'mid': (1 - alpha) * (1 - hidden).mean()}
    assert math.isclose(reduced['hot'] - exact['hot'], np.mean(coverage * hidden) - coverage.mean() * hidden.mean())
    pixel = 30

    def block(x, y, tones):
        for index, tone in enumerate(tones):
            px, py = x + index % 2 * pixel, y + index // 2 * pixel
            if tone:
                s.rect(px + 1, py + 1, pixel - 2, pixel - 2, tone, 7)
            else:
                s.rect(px + 2, py + 2, pixel - 4, pixel - 4, 'none', 6, 'pale', 1.5)

    s.math(448, 110, '*S*')
    block(472, 75, ['accent' if value else None for value in coverage])
    s.math(448, 226, '*D*')
    block(472, 191, ['hot' if value else 'mid' for value in hidden])
    s.text(596, 62, 'blend', 14, 'soft')
    block(596, 75, ['accent' if a else 'hot' if b else 'mid' for a, b in zip(coverage, hidden)])
    s.text(748, 62, 'then reduce', 14, 'soft')
    s.arrow('M544 103H586')
    s.arrow('M544 209C566 209 562 119 586 119')
    s.arrow('M668 105H738')
    shares(s, 748, 90, 112, 30, [(share, tone) for tone, share in exact.items() if share])
    s.text(596, 178, 'reduce', 14, 'soft')
    s.rect(597, 192, 28, 26, 'accent', 7)
    s.rect(628, 193, 26, 24, 'none', 6, 'pale', 1.5)
    shares(s, 596, 224, 60, 26, [(.5, 'hot'), (.5, 'mid')], 7)
    s.text(748, 178, 'then blend', 14, 'soft')
    s.arrow('M544 117C566 117 562 205 586 205')
    s.arrow('M544 223C560 223 566 237 586 237')
    s.arrow('M668 221H738')
    shares(s, 748, 206, 112, 30, [(share, tone) for tone, share in reduced.items() if share])
    s.save('composition-level.svg')


def srgb_encode(value):
    return 12.92 * value if value <= .0031308 else 1.055 * value ** (1 / 2.4) - .055


def blend_areas():
    s = Svg(880, 288, 'Blending by coverage',
            'A pixel divided by the coverage of the source and the backdrop. The blend function applies where both cover it. A clipped source adds nothing outside the backdrop. A curve shows white over black in both blend spaces.')
    width = (880 - 48) / 3
    source, backdrop, side = .62, .7, 196
    for index, title in enumerate(('Layer', 'Clipped layer')):
        left = index * (width + 24)
        s.rect(left, 0, width, 288)
        s.head(left + 20, 32, title)
        x, y = left + (width - side) / 2 + 8, 52
        split_x, split_y = x + side * source, y + side * (1 - backdrop)
        areas = [((x, split_y, split_x - x, y + side - split_y), 'accent', '*B*(*S*, *D*)', True),
                 ((split_x, split_y, x + side - split_x, y + side - split_y), 'mid', '*D*', False),
                 ((x, y, split_x - x, split_y - y), 'hot' if index == 0 else 'well', '*S*' if index == 0 else '', False),
                 ((split_x, y, x + side - split_x, split_y - y), 'well', '', False)]
        for (ax, ay, aw, ah), tone, label, _ in areas:
            s.rect(ax + 1.5, ay + 1.5, aw - 3, ah - 3, tone, 9)
            if label:
                for match in ('*S*', '*D*', '*B*'):
                    label = label.replace(match, f'<tspan font-style="italic">{match[1]}</tspan>')
                s.text(ax + aw / 2, ay + ah / 2 + 6, label, 17, 'on', 600, 'middle')
        s.math(x + side * source / 2, y + side + 24, '*α*_{s}', 16, 'middle')
        s.math(x - 12, (split_y + y + side) / 2 + 5, '*α*_{d}', 16, 'end')
    left = 2 * (width + 24)
    s.rect(left, 0, width, 288)
    s.head(left + 20, 32, 'White over black')
    x0, y0, x1, y1 = left + 28, 248, left + width - 20, 52
    s.path(f'M{x0:.1f} {y1}V{y0}H{x1:.1f}', 'mid', width=1.5)
    samples = np.concatenate([np.linspace(0, .05, 30), np.linspace(.05, 1, 80)])
    point = lambda a, b: f'{x0 + a * (x1 - x0):.1f} {y0 - b * (y0 - y1):.1f}'
    s.path('M' + 'L'.join(point(a, srgb_encode(a)) for a in samples), 'mid', width=2.5)
    s.path(f'M{point(0, 0)}L{point(1, 1)}', 'accent', width=2.5)
    s.text(x0 + .20 * (x1 - x0), y0 - .66 * (y0 - y1), 'Linear', 14, 'soft', anchor='middle')
    s.text(x0 + .60 * (x1 - x0), y0 - .36 * (y0 - y1), 'Perceptual', 14, 'accent', 600)
    s.math(x1, y0 + 24, '*α*_{s}', 16, 'end')
    s.save('composition-blend.svg')


evaluation_order()
working_halves()
page_names()
view_level()
blend_areas()

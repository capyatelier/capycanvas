import numpy as np

from kit import Svg

WIDTH = 880
LOCATIONS = 4096
MOST_STOPS = 32
FIT_LEVELS = .05
GUARDS = (1, 64)
KEPT_TILES = {(1, 0), (2, 0), (0, 1), (1, 1), (2, 1), (3, 1), (1, 2), (2, 2)}


def trace(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def tiles(s, x, y, cell=26, gap=4):
    for row in range(3):
        for column in range(5):
            left, top = x + column * (cell + gap), y + row * (cell + gap)
            if (column, row) in KEPT_TILES:
                s.rect(left, top, cell, cell, 'accent', 6)
            else:
                s.rect(left, top, cell, cell, 'none', 6, 'pale', 1.5)


def planes(s, x, y, tone):
    for index, name in enumerate('ARGB'):
        left, top = x + index * 20, y + index * 10
        s.rect(left, top, 58, 56, tone, 8, 'card', 2)
        s.text(left + 7, top + 17, name, 14, 'on', 700)


def file_bar(s, x, y, width, live, tone, records=6, height=30):
    spans = [('head', 26), ('records', 58), ('layer', 34), ('layer', 22), ('layer', 48), ('layer', 28), ('layer', 40), ('merged', 0)]
    left, places = x, {}
    spans[-1] = ('merged', width - sum(span + 3 for _, span in spans[:-1]))
    layer = 0
    for name, span in spans:
        fill = 'mid' if name in ('head', 'records') else 'pale'
        if name == 'layer':
            layer += 1
            fill = tone if layer == live else 'pale'
        s.rect(left, y, span, height, fill, 6)
        places[f'layer{layer}' if name == 'layer' else name] = (left, span)
        left += span + 3
    return places


def stream():
    s = Svg(WIDTH, 372, 'One layer at a time', 'Reading takes one layer from the file, decodes its planes, cuts a band of 256 rows into tiles and keeps the tiles that hold paint. Writing goes the other way and patches the layer record afterwards.')
    s.rect(0, 0, WIDTH, 176)
    s.head(20, 34, 'Read')
    places = file_bar(s, 24, 80, 330, 3, 'accent')
    s.text(places['records'][0] + places['records'][1] / 2, 134, 'records', 14, anchor='middle')
    s.text(places['layer3'][0] + places['layer3'][1] / 2, 134, 'layer', 14, anchor='middle')
    s.text(places['merged'][0] + places['merged'][1] / 2, 134, 'merged', 14, anchor='middle')
    s.arrow('M366 95H398', 'accent')
    planes(s, 412, 52, 'accent')
    s.arrow('M544 95H574', 'accent')
    s.rect(588, 82, 76, 26, 'accent', 8)
    s.text(626, 134, '256 rows', 14, anchor='middle')
    s.arrow('M676 95H704', 'accent')
    tiles(s, 716, 52)
    s.rect(0, 196, WIDTH, 176)
    s.head(20, 230, 'Write')
    tiles(s, 24, 248)
    s.arrow('M184 291H212', 'hot')
    s.rect(226, 278, 76, 26, 'hot', 8)
    s.text(264, 330, '≤ 16 MiB', 14, anchor='middle')
    s.arrow('M314 291H344', 'hot')
    for index, (name, width) in enumerate((('A', 66), ('R', 112), ('G', 104), ('B', 90))):
        top = 249 + index * 22
        s.rect(358, top, width, 18, 'hot', 6)
        s.text(366, top + 14, name, 14, 'on', 700)
    s.arrow('M482 291H512', 'hot')
    places = file_bar(s, 526, 276, 330, 3, 'hot')
    record, layer = (places[name][0] + places[name][1] / 2 for name in ('records', 'layer3'))
    s.arrow(f'M{layer:.1f} 312C{layer:.1f} 344 {record:.1f} 344 {record:.1f} 314', 'hot')
    s.text(layer + 8, 346, 'rectangle, lengths', 14)
    s.save('layered-files-stream.svg')


def tiff():
    fields = (('signature', 'MIB8', '8BIM', True), ('key', 'ryaL', 'Layr', True),
              ('length', ('C0', 'A4', '01', '00'), ('00', '01', 'A4', 'C0'), True),
              ('rectangle', ('40', '01', '00', '00'), ('00', '00', '01', '40'), True),
              ('samples', ('7F', 'C0', '80', '12'), ('7F', 'C0', '80', '12'), False))
    s = Svg(WIDTH, 236, 'Byte order', 'The same fields in a little-endian TIFF and in a PSD. Signature, key, length and rectangle are reversed, and the pixel samples are not.')
    s.rect(0, 0, WIDTH, 236)
    cell, gap, wide = 32, 14, 34
    x, top, bottom, height = 116, 58, 172, 32
    s.label(22, top + 21, 'II TIFF')
    s.label(22, bottom + 21, 'PSD')
    for index, (name, little, big, reversed_order) in enumerate(fields):
        assert list(big) == (list(little)[::-1] if reversed_order else list(little))
        tone, fill = ('hot', 'warm') if reversed_order else ('accent', 'select')
        s.text(x + cell * 2 - 1, 38, name, 14, 'soft', anchor='middle')
        for at in range(4):
            to = 3 - at if reversed_order else at
            a, b = x + at * cell + cell / 2 - 1, x + to * cell + cell / 2 - 1
            s.path(f'M{a} {top + height + 3}C{a} {top + 72} {b} {bottom - 40} {b} {bottom - 3}', tone, width=2)
            for row, value in ((top, little[at]), (bottom, big[at])):
                s.rect(x + at * cell, row, cell - 2, height, fill, 7)
                s.text(a, row + 21, value, 14, 'ink', 600, 'middle')
        x += 4 * cell
        if index in (2, 3):
            for row in (top, bottom):
                for dot in range(3):
                    s.dot(x + wide / 2 - 9 + dot * 8, row + height / 2, 2, 'mid')
        x += wide if index in (2, 3) else gap
    s.save('layered-files-tiff.svg')


def smooth_ramp(stops, at, weighted=False):
    where, value = np.array(stops, float).T
    span = np.diff(where)
    slope = np.diff(value) / span
    before, after = np.r_[0, slope], np.r_[slope, 0]
    left, right = np.r_[span[0], span], np.r_[span, span[-1]]
    tangent = (before * left + after * right) / (left + right) if weighted else (before + after) / 2
    i = np.clip(np.searchsorted(where, at, 'right') - 1, 0, len(span) - 1)
    u = (at - where[i]) / span[i]
    result = ((2 * u**3 - 3 * u**2 + 1) * value[i] + (u**3 - 2 * u**2 + u) * span[i] * tangent[i]
              + (3 * u**2 - 2 * u**3) * value[i + 1] + (u**3 - u**2) * span[i] * tangent[i + 1])
    return np.clip(result, np.minimum(value[i], value[i + 1]), np.maximum(value[i], value[i + 1]))


def baked_stops(target, authored):
    tolerance = FIT_LEVELS / 255
    knots = sorted({0, LOCATIONS, *authored})

    def worst(low, high):
        at = np.arange(low, high + 1)
        line = target[low] + (target[high] - target[low]) * (at - low) / (high - low)
        error = np.abs(line - target[low:high + 1])
        return error.max(), int(at[error.argmax()])

    while len(knots) < MOST_STOPS:
        error, at = max((worst(*pair) for pair in zip(knots, knots[1:])), key=lambda found: found[0])
        if error <= tolerance:
            break
        knots = sorted(knots + [at])
    index = 1
    while index + 1 < len(knots):
        if worst(knots[index - 1], knots[index + 1])[0] <= tolerance:
            knots.pop(index)
        else:
            index += 1
    return knots, max(worst(*pair)[0] for pair in zip(knots, knots[1:])) * 255


def guarded(stops):
    knots, value = [round(at * LOCATIONS) for at, _ in stops], [v for _, v in stops]
    guards = {min(max(knot + side * step, 0), LOCATIONS) for knot in knots for step in GUARDS for side in (-1, 1)} - set(knots)
    return sorted([(knot / LOCATIONS, v) for knot, v in zip(knots, value)] + [(at / LOCATIONS, np.interp(at, knots, value)) for at in guards])


def gradient():
    s = Svg(WIDTH, 280, 'Gradients', 'A smooth ramp between two stops and the 32 stops that replace it. Two possible curves through unevenly spaced stops. An exported stop with guard stops 64 locations to each side, which keep the corner.')
    at = np.arange(LOCATIONS + 1) / LOCATIONS
    y0, w, h = 236, 232, 172

    def card(index, name, more=None):
        left = index * 300
        s.rect(left, 0, 280, 280)
        s.head(left + 20, 34, name, more)
        s.path(f'M{left + 24} {y0 - h}V{y0}H{left + 24 + w}', 'mid', width=1.5)
        return lambda x, y: (left + 24 + w * x, y0 - h * y)

    place = card(0, 'Baked', '32 stops')
    ends = [(0, 0), (1, 1)]
    curve = smooth_ramp(ends, at)
    assert np.allclose(curve, .5 * at + 1.5 * at**2 - at**3)
    knots, error = baked_stops(curve, (0, LOCATIONS))
    assert len(knots) == MOST_STOPS and error < .08 and round(curve[LOCATIONS // 4] * 255) == 52
    s.path(trace(place(*p) for p in ends), 'mid', width=1.5, dash='2 6')
    s.path(trace(place(*p) for p in zip(at[::32], curve[::32])), 'hot', width=2.5)
    for knot in knots:
        s.dot(*place(knot / LOCATIONS, curve[knot]), 3.4, 'accent')

    place = card(1, 'Ambiguous')
    uneven = [(0, .06), (.24, .86), (1, .3)]
    plain, weighted = smooth_ramp(uneven, at), smooth_ramp(uneven, at, True)
    assert np.abs(plain - weighted).max() * 255 > .5
    s.path(trace([place(*p) for p in zip(at[::32], plain[::32])] + [place(*p) for p in zip(at[::-32], weighted[::-32])]) + 'Z', 'none', 'warm', 0)
    s.path(trace(place(*p) for p in zip(at[::32], weighted[::32])), 'mid', width=2.5)
    s.path(trace(place(*p) for p in zip(at[::32], plain[::32])), 'hot', width=2.5)
    for p in uneven:
        s.dot(*place(*p), 5.5, 'ink')
        s.dot(*place(*p), 3, 'card')
    s.text(place(.5, 0)[0], y0 + 26, 'mean or weighted slope', 14, anchor='middle')

    place = card(2, 'Exported')
    stops = [(0, .1), (.5, .9), (1, .2)]
    reach = 100
    zoom = np.linspace(LOCATIONS / 2 - reach, LOCATIONS / 2 + reach, 401)
    eased, held = smooth_ramp(stops, zoom / LOCATIONS), smooth_ramp(guarded(stops), zoom / LOCATIONS)
    straight = np.interp(zoom / LOCATIONS, *np.array(stops).T)
    assert np.allclose(smooth_ramp(guarded(stops), at), np.interp(at, *np.array(stops).T))
    low, high = straight.min() - .006, .9 + .012
    locate = lambda location, v: place((location - LOCATIONS / 2 + reach) / 2 / reach, (v - low) / (high - low))
    s.path(trace(locate(*p) for p in zip(zoom, eased)), 'mid', width=2.5)
    s.path(trace(locate(*p) for p in zip(zoom, held)), 'accent', width=3)
    for step in (-64, 64):
        location = LOCATIONS / 2 + step
        x, y = locate(location, np.interp(location / LOCATIONS, *np.array(stops).T))
        s.dot(x, y, 5, 'accent')
        s.path(f'M{x:.1f} {y0 - 5}V{y0 + 5}', 'mid', width=1.5)
        s.text(x, y0 + 26, f'{"−" if step < 0 else "+"}64', 14, anchor='middle')
    for step in (-1, 1):
        x = locate(LOCATIONS / 2 + step, 0)[0]
        s.path(f'M{x:.1f} {y0 - 5}V{y0 + 5}', 'mid', width=1)
    x, y = locate(LOCATIONS / 2, .9)
    s.text(x, y0 + 26, '±1', 14, anchor='middle')
    s.dot(x, y, 6, 'ink')
    s.dot(x, y, 3.2, 'card')
    s.save('layered-files-gradient.svg')


def unmatte(stored, alpha):
    return min((max(stored + alpha - 255, 0) * 255 + alpha // 2) // alpha, 255)


def matte():
    s = Svg(WIDTH, 280, 'White matte', 'Left, the color recovered from a stored value for three opacities, with coarser steps at low opacity. Right, stored colors against opacity: a matted edge stays above the line where white shows through, a straight edge drops below it.')
    size, y0 = 186, 238
    s.rect(0, 0, 428, 280)
    s.head(20, 34, 'Remove')
    x0 = 48
    s.path(f'M{x0} {y0 - size}V{y0}H{x0 + size}', 'mid', width=1.5)
    for alpha, tone, name in ((255, 'mid', '1'), (128, 'warm', '½'), (26, 'hot', '⅒')):
        points = []
        for stored in range(255 - alpha, 256):
            value = unmatte(stored, alpha)
            points += [(stored, value), (min(stored + 1, 255), value)]
        s.path(trace((x0 + size * x / 255, y0 - size * y / 255) for x, y in points), 'hot' if alpha == 128 else tone, width=2, opacity=.55 if alpha == 128 else 1)
    s.math(x0 + size, y0 + 24, '*s*', 15, 'end')
    s.math(x0 - 12, y0 - size + 12, '*c*', 15, 'end')
    for alpha, name, stored in ((255, 'α = 1', 96), (128, '½', 168), (26, '⅒', 236)):
        s.math(x0 + size * stored / 255 - 10, y0 - size * unmatte(stored, alpha) / 255 - 4, name, 15, 'end')
    s.math(262, 116, '*s* = α*c* + 1 − α', 16)
    s.math(262, 148, '*c* = (*s* − 1 + α)/α', 16)
    s.rect(452, 0, 428, 280)
    s.head(472, 34, 'Detect')
    x0 = 500
    place = lambda alpha, stored: (x0 + size * alpha / 255, y0 - size * stored / 255)
    s.shape([place(0, 0), place(0, 253), place(253, 0)], 'well', 3)
    s.path(f'M{x0} {y0 - size}V{y0}H{x0 + size}', 'mid', width=1.5)
    color = 80
    alphas = np.arange(14, 256, 17)
    matted = [(a, (color * a + 255 * (255 - a) + 127) // 255) for a in alphas]
    assert all(v + a + 2 >= 255 for a, v in matted)
    assert min(a for a in range(1, 256) if color + a + 2 >= 255) == 173
    for a, v in matted:
        s.dot(*place(a, v), 4.2, 'accent')
    for a in alphas:
        s.dot(*place(a, color), 4.2, 'hot')
    s.math(x0 + size, y0 + 24, 'α', 15, 'end')
    s.math(x0 - 12, y0 - size + 12, '*s*', 15, 'end')
    s.dot(722, 100, 5, 'accent')
    s.label(736, 105, 'matted')
    s.dot(722, 132, 5, 'hot')
    s.label(736, 137, 'straight')
    s.shape([(715, 158), (729, 158), (729, 172), (715, 172)], 'well', 4)
    s.math(736, 170, '*s* &lt; 1 − α', 16)
    s.save('layered-files-matte.svg')


def runs():
    s = Svg(WIDTH, 330, 'Clipped adjustment', 'In the file, three layers are clipped to a Multiply base and the middle one is an adjustment. In the drawing, the base, the paint below the adjustment and the adjustment are in an isolated group that carries Multiply, and the last layer is clipped to the group.')

    def row(x, y, w, name, tone='well', ink='ink', more=None):
        s.rect(x, y, w, 34, tone, 9)
        s.text(x + 14, y + 22, name, 15, ink, 600)
        if more:
            s.text(x + w - 14, y + 22, more, 14, 'soft' if ink == 'ink' else ink, anchor='end')

    s.rect(0, 0, 428, 330)
    s.head(20, 34, 'File')
    rows = [64, 114, 164, 214, 274]
    for y, name, tone, ink in ((rows[0], 'Paint', 'well', 'ink'), (rows[1], 'Adjustment', 'hot', 'on'), (rows[2], 'Paint', 'well', 'ink')):
        row(56, y, 348, name, tone, ink)
        s.path(f'M50 {y + 17}H46Q36 {y + 17} 36 {y + 27}', 'soft')
    s.arrow(f'M36 {rows[0] + 27}V{rows[3] - 3}')
    row(24, rows[3], 380, 'Base', 'select', more='Multiply, 60%')
    row(24, rows[4], 380, 'Paint')
    s.rect(452, 0, 428, 330)
    s.head(472, 34, 'Drawing')
    row(508, 52, 348, 'Paint')
    s.path('M502 69H498Q488 69 488 79', 'soft')
    s.arrow('M488 79V95')
    s.rect(468, 98, 396, 164, 'none', 16, 'accent', 2)
    s.text(484, 121, 'Isolated group', 15, 'ink', 600)
    s.text(848, 121, 'Multiply, 60%', 14, anchor='end')
    row(484, 132, 364, 'Adjustment', 'hot', 'on')
    row(516, 174, 332, 'Paint')
    s.path('M510 191H506Q498 191 498 201', 'soft')
    s.arrow('M498 201V213')
    row(484, 216, 364, 'Base', 'select', more='Normal, 100%')
    row(476, 274, 380, 'Paint')
    s.save('layered-files-runs.svg')


for draw in (stream, tiff, gradient, matte, runs):
    draw()

import math

import numpy as np

from kit import Svg, paint, rounded, box

ACROSS = 880
TURN = 6.283185307
PER_MM = 300 / 25.4


class Sheet:
    period, texel = 64., 64 / 756


def smoothstep(low, high, value):
    t = np.clip((value - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def mix(a, b, t):
    return a + (b - a) * t


def hashed(x, y, salt, tag=0x9e3779b9):
    x, y = np.broadcast_arrays(np.asarray(x, np.int64), np.asarray(y, np.int64))
    lanes = [x, y, np.full(x.shape, salt, np.int64), np.full(x.shape, tag, np.int64)]
    with np.errstate(over='ignore'):
        a, b, c, d = ((lane & 0xffffffff).astype(np.uint32) * np.uint32(1664525) + np.uint32(1013904223) for lane in lanes)
        for turn in range(2):
            a = a + b * d
            b = b + c * a
            c = c + a * b
            d = d + b * c
            if turn == 0:
                a, b, c, d = (v ^ (v >> np.uint32(16)) for v in (a, b, c, d))
    return tuple((v >> np.uint32(8)) / 16777216. for v in (a, b, c, d))


class Grid:
    def __init__(self, width, height):
        self.count = [max(int(np.round(Sheet.period / max(size, 1e-4))), 1) for size in (width, height)]
        self.cell = [Sheet.period / count for count in self.count]

    def find(self, x, y):
        return np.floor(x / self.cell[0]).astype(np.int64), np.floor(y / self.cell[1]).astype(np.int64)

    def random(self, column, row, salt):
        return hashed(np.mod(column, self.count[0]), np.mod(row, self.count[1]), salt)


NEIGHBORS = [(i, j) for j in (-1, 0, 1) for i in (-1, 0, 1)]


def noise(x, y, size, seed):
    grid = Grid(*size)
    column, row = grid.find(x, y)
    fx, fy = x / grid.cell[0] - column, y / grid.cell[1] - row
    fade = lambda f: f ** 3 * (f * (f * 6 - 15) + 10)

    def corner(i, j):
        angle = TURN * grid.random(column + i, row + j, seed)[0]
        return np.cos(angle) * (fx - i) + np.sin(angle) * (fy - j)
    across, down = fade(fx), fade(fy)
    return 1.4 * mix(mix(corner(0, 0), corner(1, 0), across), mix(corner(0, 1), corner(1, 1), across), down)


def fbm(x, y, size, octaves, seed):
    total = sum(.5 ** o * noise(x, y, (size[0] * .5 ** o, size[1] * .5 ** o), seed + 7919 * o) for o in range(octaves))
    return total / sum(.5 ** o for o in range(octaves))


def warped(x, y, amount, size, seed):
    return x + amount * fbm(x, y, (size, size), 3, seed), y + amount * fbm(x, y, (size, size), 3, seed + 101)


def nearest_site(x, y, size, jitter, seed):
    grid = Grid(size, size)
    column, row = grid.find(x, y)
    first, share = np.full(x.shape, 1e9), np.zeros(x.shape)
    for i, j in NEIGHBORS:
        r = grid.random(column + i, row + j, seed)
        d = np.hypot(x - (column + i + .5 + jitter * (r[0] - .5)) * grid.cell[0], y - (row + j + .5 + jitter * (r[1] - .5)) * grid.cell[1]) / min(grid.cell)
        share = np.where(d < first, r[2], share)
        first = np.minimum(first, d)
    return first, share


def lines(x, y, spacing, spread, width, wobble, seed):
    grid = Grid(spacing, Sheet.period)
    lane_index = grid.find(x, y)[0]
    drawn, pitch = max(width, Sheet.texel), grid.cell[0]
    nearest = np.full(x.shape, 1e9)
    for k in (-1, 0, 1):
        lane = (lane_index + k + .5) * pitch
        shift = spread * pitch * (grid.random(lane_index + k, 0, seed)[0] - .5)
        nearest = np.minimum(nearest, np.abs(x - lane - shift - wobble * noise(lane, y, (pitch, 8 * pitch), seed + 1)))
    return width / drawn * smoothstep(.5 * drawn, 0, nearest), nearest


def thread(across, radius):
    return np.sqrt(1 - np.clip(across / np.maximum(radius, 1e-4), -1, 1) ** 2)


def weave(x, y, pitch, irregularity, seed):
    pairs = Grid(2 * pitch[0], 2 * pitch[1])
    step = [.5 * cell for cell in pairs.cell]
    column, row = np.floor(x / step[0]).astype(np.int64), np.floor(y / step[1]).astype(np.int64)
    cloth = np.zeros(x.shape)
    for k in (-1, 0, 1):
        i = np.mod(column + k, 2 * pairs.count[0])
        r = hashed(i, 0, seed)
        slub = 1 + .6 * irregularity * np.maximum(noise(r[0] * 64, y, (step[0], 6), seed + 2), 0)
        middle = (column + k + .5 + .25 * irregularity * (r[1] - .5)) * step[0]
        lift = .5 + .5 * np.cos(math.pi * (y / step[1] - .5 + i))
        cloth = np.maximum(cloth, thread(x - middle, .5 * step[0] * (.8 + .3 * irregularity * (r[2] - .5)) * slub) * (.55 + .45 * lift))
        j = np.mod(row + k, 2 * pairs.count[1])
        r = hashed(0, j, seed + 1)
        slub = 1 + .6 * irregularity * np.maximum(noise(x, r[0] * 64, (6, step[1]), seed + 3), 0)
        middle = (row + k + .5 + .4 * irregularity * (r[1] - .5)) * step[1]
        lift = .5 - .5 * np.cos(math.pi * (x / step[0] - .5 + j))
        cloth = np.maximum(cloth, thread(y - middle, .5 * step[1] * (.8 + .4 * irregularity * (r[2] - .5)) * slub) * (.55 + .45 * lift))
    return cloth


def fibers(x, y, length, width, density, alignment, curl, seed):
    grid = Grid(.75 * length, .75 * length)
    column, row = grid.find(x, y)
    drawn = max(width, Sheet.texel)
    height = np.zeros(x.shape)
    for i, j in NEIGHBORS:
        count = np.minimum(np.floor(density * grid.cell[0] * grid.cell[1] + grid.random(column + i, row + j, seed)[0]), 64)
        for k in range(int(count.max())):
            r = grid.random(column + i, row + j, seed + 977 * (k + 1))
            s = grid.random(column + i, row + j, seed + 977 * (k + 1) + 1)
            span = length * (.5 + r[3])
            dx, dy = x - (column + i + r[0]) * grid.cell[0], y - (row + j + r[1]) * grid.cell[1]
            angle = math.pi * (1 - alignment) * (r[2] - .5)
            along, across = dx * np.cos(angle) + dy * np.sin(angle), dy * np.cos(angle) - dx * np.sin(angle)
            t = np.clip(along / span, -.5, .5)
            distance = np.hypot(along - t * span, across - curl * span * (s[0] - .5) * (1 - 4 * t * t))
            dive = .55 + .45 * np.sin(TURN * (s[1] * 3 + 1) * t + TURN * s[2])
            reached = (k < count) & (dx * dx + dy * dy <= (.5 * span + drawn) ** 2)
            height = np.where(reached, np.maximum(height, width / drawn * dive * thread(distance, .5 * drawn)), height)
    return height


def smooth_min(a, b, k):
    h = np.clip(.5 + .5 * (b - a) / k, 0, 1)
    return mix(b, a, h) - k * h * (1 - h)


def watercolor(x, y, felt=1., pressing=.45, seed=1):
    qx, qy = warped(x, y, .6 * felt, 3 * felt, seed)
    mounds = 1 - nearest_site(qx, qy, felt, .9, seed + 1)[0] ** 2
    pressed = smooth_min(mounds, mix(1.2, .4, pressing), mix(.25, .6, pressing)) + mix(.6, .35, pressing) * fbm(x, y, (.3 * felt, .3 * felt), 3, seed + 2)
    cotton = smooth_min(fibers(x, y, 2., .08, 2., 0., .5, seed + 3), mix(1., .2, pressing), .15)
    wool = fibers(qx, qy, 3., .1, 1., 0., 1., seed + 4)
    return mix(120., 10., pressing) * pressed + mix(40., 44., pressing) * cotton - mix(30., 16., pressing) * wool


def laid(x, y, seed=1):
    wires = lines(x, y, 1., .04, 1., .04, seed)[0]
    chains, away = lines(y, x, 25., .06, .6, .15, seed + 1)
    felt = fbm(*warped(x, y, .3, 1.5, seed + 2), (.7, .7), 3, seed + 3)
    return 22 * wires * (1 - chains) - 8 * chains + 5 * np.exp(-(away / 3) ** 2) + 14 * felt + 26 * fbm(x, y, (.15, .6), 2, seed + 4)


def honeycomb(x, y, pitch=1.1, seed=1):
    grid = Grid(pitch, 1.7 * pitch)
    qx, qy = warped(x, y, .1 * pitch, 5 * pitch, seed)
    column, row = grid.find(qx, qy)
    dimple = np.zeros(x.shape)
    for i, j in NEIGHBORS:
        r = grid.random(column + i, row + j, seed + 1)
        angle = .15 * (r[2] - .5)
        for k in (0, 1):
            site = [.25 + .5 * k + .08 * (r[2 * k + axis] - .5) for axis in (0, 1)]
            dx, dy = qx - (column + i + site[0]) * grid.cell[0], qy - (row + j + site[1]) * grid.cell[1]
            turned = (np.cos(angle) * dx + np.sin(angle) * dy) / (.56 * pitch), (np.cos(angle) * dy - np.sin(angle) * dx) / (.44 * pitch)
            dimple = np.maximum(dimple, smoothstep(0, -.3 * pitch, (np.hypot(*turned) - 1) * .44 * pitch))
    return 40 * (1 - dimple) + 25 * fibers(x, y, pitch, .05, 6., 0., .6, seed + 2)


def sanded(x, y, grit=.035, seed=1):
    distance, share = nearest_site(x, y, 1.5 * grit, 1., seed)
    size = .6 + .8 * share
    return 40 * smooth_min(1.3 * size * thread(distance, .6 * size), .9, .2) + 8 * fbm(x, y, (.5, .5), 3, seed + 1)


def washi(x, y, seed=1):
    return 22 * fbm(x, y, (.4, .4), 3, seed + 2) + 18 * fibers(x, y, 6., .1, .6, .5, .4, seed + 3)


def canvas(x, y, threads=13., irregularity=.5, priming=.7, seed=1):
    pitch = 10 / threads, 10 / (.9 * threads)
    cloth, level = weave(x, y, pitch, irregularity, seed), 0
    for tap in range(12):
        reach, angle = .7 * pitch[0] * math.sqrt((tap + .5) / 12), 2.39996323 * tap
        level = level + weave(x + reach * math.cos(angle), y + reach * math.sin(angle), pitch, irregularity, seed) / 12
    ground = mix(cloth, np.maximum(cloth, level + .2), priming)
    return mix(500., 120., priming) * 13 / threads * ground + 8 * priming * fbm(x, y, (.4, .4), 3, seed + 1)


PAPERS = {
    'Cold press': (watercolor, 128, {}), 'Hot press': (watercolor, 128, dict(felt=2., pressing=.85)), 'Rough': (watercolor, 128, dict(felt=3., pressing=.05)),
    'Pastel': (honeycomb, 64, {}), 'Ingres': (laid, 175, {}), 'Canvas': (canvas, 64, {}), 'Washi': (washi, 175, {}), 'Sanded': (sanded, 64, {}),
}


def program(name, per_mm=PER_MM):
    height, period, values = PAPERS[name]
    texels = round(period * per_mm)
    Sheet.period, Sheet.texel = float(period), period / texels
    return (lambda x, y: height(np.mod(x, period), np.mod(y, period), **values)), texels


def probe(name, per_mm=PER_MM):
    height = program(name, per_mm)[0]
    row, column = np.mgrid[0:256, 0:256]
    r = hashed(column, row, 0x51ed270b, 0x85ebca6b)
    heights = np.sort(height(r[0] * Sheet.period, r[1] * Sheet.period).ravel())
    return heights, heights[round(65535 * .005)], heights[round(65535 * .995)]


def baked(name, left, top, width, height, per_mm=PER_MM, jitter=.5):
    low, high = probe(name, per_mm)[1:]
    surface, texels = program(name, per_mm)
    row, column = np.mgrid[top:top + height, left:left + width]
    column, row = np.mod(column, texels), np.mod(row, texels)
    r = hashed(column, row, 0x6a09e667, 0x85ebca6b)
    reach = jitter * np.sqrt(-2 * np.log(np.maximum(r[0], 1e-7)))
    values = surface((column + .5 + reach * np.cos(TURN * r[1])) * Sheet.texel, (row + .5 + reach * np.sin(TURN * r[1])) * Sheet.texel)
    return np.round(np.clip((values - low) / (high - low), 0, 1) * 255) / 255, high - low


def slopes(name, left, top, width, height):
    heights, relief = baked(name, left - 1, top - 1, width + 2, height + 2)
    at = lambda i, j: heights[1 + j:height + 1 + j, 1 + i:width + 1 + i]
    unit = relief / (Sheet.texel * 1000) / 8
    return (unit * (at(1, -1) + 2 * at(1, 0) + at(1, 1) - at(-1, -1) - 2 * at(-1, 0) - at(-1, 1)),
            unit * (at(-1, 1) + 2 * at(0, 1) + at(1, 1) - at(-1, -1) - 2 * at(0, -1) - at(1, -1)))


def lit(slope, visibility, degrees=225):
    angle = math.radians(degrees)
    return np.maximum(0, 1 - visibility * (slope[0] * math.cos(angle) + slope[1] * math.sin(angle)))


def displayed(linear):
    return np.clip(linear, 0, 1) ** (1 / 2.2)


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def runs(chosen, upright):
    cells = chosen.T if upright else chosen
    parts, at = [], (0, 0)
    for row, line in enumerate(cells):
        edges = np.flatnonzero(np.diff(np.concatenate(([0], line.astype(np.int8), [0]))))
        for start, stop in zip(edges[::2], edges[1::2]):
            dx, dy = (row - at[1], start - at[0]) if upright else (start - at[0], row - at[1])
            parts.append(f'm{dx}{" " if dy >= 0 else ""}{dy}{"v" if upright else "h"}{stop - start}')
            at = stop, row
    return ''.join(parts)


def field(s, x, y, side, values, name, tone='graphite', levels=7, ground='paper', radius=12):
    height, width = values.shape
    steps = np.round(np.clip(values, 0, 1) * levels).astype(int)
    s.defs.append(f'<clipPath id="{name}"><path d="{rounded(box(x, y, width * side, height * side), radius)}"/></clipPath>')
    parts = []
    for step in range(1, levels + 1):
        d = min((runs(steps == step, upright) for upright in (False, True)), key=len)
        if d:
            upright = 'v' in d
            parts.append(f'<path d="M{".5 0" if upright else "0 .5"}{d}" stroke-opacity="{step / levels:.2f}"/>')
    s.add(f'<g clip-path="url(#{name})"><rect x="{x}" y="{y}" width="{width * side}" height="{height * side}" {paint(ground)}/>'
          f'<g transform="translate({x} {y})scale({side})" {paint("none", tone)} stroke-width="1" shape-rendering="crispEdges">{"".join(parts)}</g></g>')


def gray(shade, base=.67):
    return 1 - displayed(base * shade)


def surfaces():
    s = Svg(ACROSS, 374, 'Six surfaces from their programs',
            'Crops of six papers baked at 300 pixels per inch and lit from the upper left. Cold press has soft mounds with fibers, Pastel staggered oval dimples, Ingres upright laid lines crossed by a chain line, Canvas a plain weave, Washi long fibers over pulp, and Sanded fine grit.')
    side, columns, rows = 2.4, 115, 63
    crops = (('Cold press', 200, 200), ('Pastel', 200, 196), ('Ingres', 200, 120), ('Canvas', 200, 200), ('Washi', 300, 420), ('Sanded', 200, 200))
    for index, (name, left, top) in enumerate(crops):
        x, y = index % 3 * 302, index // 3 * 194
        field(s, x, y, side, gray(lit(slopes(name, left, top, columns, rows), 4)), f'surface-{index}', levels=10)
        s.label(x + 4, y + rows * side + 24, name)
    millimeter = PER_MM * side
    right = 2 * 302 + columns * side - 4
    s.path(f'M{right - millimeter:.1f} 170H{right}', 'ink', width=2.5)
    s.text(right - millimeter - 8, 175, '1 mm', 14, anchor='end')
    s.save('paper-engine-surfaces.svg')


def period():
    s = Svg(ACROSS, 330, 'Two ways a sheet repeats',
            'Left, cells past the edge of the tile take the random numbers of the cell on the other side, and the mounds continue across the edge. Right, a sheet turned by 25 degrees repeats along its own two period vectors. A step as wide as the box around one period lands on a different part of the pattern.')
    count, cell, side = 6, 33, 3
    Sheet.period = float(count)
    s.rect(0, 0, 430, 330)
    outer = count + 2
    left, top, size = (430 - outer * cell) / 2, 22, outer * cell
    grain = cell // side
    row, column = np.mgrid[0:outer * grain, 0:outer * grain]
    mounds = lambda x, y, seed: 1.15 * nearest_site(np.mod(x, Sheet.period), np.mod(y, Sheet.period), 1., .9, seed)[0] ** 2
    field(s, left, top, side, mounds((column + .5) / grain - 1, (row + .5) / grain - 1, 2), 'wrap', levels=10)
    inside, edge = (left + cell, top + cell), count * cell
    s.add(f'<path d="M{left} {top}h{size}v{size}h{-size}zM{inside[0]} {inside[1]}v{edge}h{edge}v{-edge}z" clip-path="url(#wrap)" fill-rule="evenodd" {paint("card")} fill-opacity=".5"/>')
    s.rect(*inside, edge, edge, 'none', 3, 'accent', 3)
    line = 3
    for place in (0, count):
        s.rect(inside[0] + place * cell + 2, inside[1] + line * cell + 2, cell - 4, cell - 4, 'none', 7, 'hot', 3)
    y = inside[1] + (line + .5) * cell
    s.arrow(f'M{inside[0] + edge - 6} {y}H{inside[0] + cell + 8}', 'hot')
    s.math(215, top + size + 28, '*r* = hash(*c* mod *n*)', 16, 'middle')

    base, count, scale = 450, 5, 27.
    Sheet.period = float(count)
    s.rect(base, 0, 430, 330)
    angle = math.radians(25)
    x0, y0, fine = base + 16, 16, 3
    columns, rows = 398 // fine, 270 // fine
    row, column = np.mgrid[0:rows, 0:columns]
    first = np.array([math.cos(angle), math.sin(angle)]) * count * scale
    second = np.array([-math.sin(angle), math.cos(angle)]) * count * scale
    origin = np.array([base + 100., 46.])
    inverse = np.linalg.inv(np.stack([first, second], 1))
    px, py = x0 + (column + .5) * fine - origin[0], y0 + (row + .5) * fine - origin[1]
    u, v = inverse[0, 0] * px + inverse[0, 1] * py, inverse[1, 0] * px + inverse[1, 1] * py
    field(s, x0, y0, fine, mounds(u * count, v * count, 2), 'turned', levels=10)
    corners = [origin, origin + first, origin + first + second, origin + second]
    low, high = np.min(corners, 0), np.max(corners, 0)
    s.add(f'<path d="{rounded(box(*low, *(high - low)), 4)}" {paint("none", "graphite")} stroke-width="2.5" stroke-dasharray="3 6" stroke-linecap="round"/>')
    s.shape(corners, 'none', 3, 'accent', 3)
    chosen = (0, 3)
    r = Grid(1, 1).random(*chosen, 2)
    site = [(chosen[axis] + .5 + .9 * (r[axis] - .5)) / count for axis in (0, 1)]
    spot = origin + first * site[0] + second * site[1]
    for point, tone in ((spot, 'accent'), (spot + first, 'accent'), (spot + [high[0] - low[0], 0], 'hot')):
        s.dot(*point, 8.5, 'paper')
        s.dot(*point, 6, tone)
    s.math(base + 215, 22 + 264 + 28, '*u* = *B*⁻¹(*d* − *t*)', 16, 'middle')
    s.save('paper-engine-period.svg')


def bake():
    s = Svg(ACROSS, 290, 'Probe, pages, levels',
            'Left, a histogram of 65,536 heights of Cold press with its 0.5th and 99.5th percentiles, 80 micrometers apart, marked 0 and 1. Middle, the 36 pages of the tile, baked in six steps of 1, 2, 4, 8, 16 and 5 pages. Right, the heights and the slopes with their smaller levels, 3.0 and 12.2 megabytes.')
    heights, low, high = probe('Cold press')
    s.rect(0, 0, 322, 290)
    s.head(20, 34, 'Probe')
    left, right, base, tall, bins = 24, 298, 214, 150, 44
    first, last = heights[0], heights[-1]
    counts = np.histogram(heights, bins, (first, last))[0]
    pitch = (right - left) / bins
    place = lambda h: left + (h - first) / (last - first) * (right - left)
    for index, share in enumerate(counts):
        middle = first + (index + .5) * (last - first) / bins
        rise = max(share / counts.max() * tall, 1.5)
        s.rect(left + index * pitch + .75, base - rise, pitch - 1.5, rise, 'accent' if low <= middle <= high else 'mid', 2)
    for limit, value in ((low, '0'), (high, '1')):
        s.path(f'M{place(limit):.1f} {base + 8}V{base - tall * .62:.1f}', 'ink', width=2)
        s.math(place(limit), base - tall * .62 - 9, value, 16, 'middle')
    s.add(f'<path d="M{place(low) + 4:.1f} {base + 24}H{place(high) - 4:.1f}" {paint("none", "soft")} stroke-width="2" marker-start="url(#ink)" marker-end="url(#ink)"/>')
    s.math((place(low) + place(high)) / 2, base + 50, f'{high - low:.0f} µm', 15, 'middle')

    s.rect(342, 0, 306, 290)
    s.head(362, 34, 'Pages', '256 px')
    texels = program('Cold press')[1]
    unit = 216 / texels
    x0, y0 = 342 + (306 - 216) / 2, 52
    done, step, owners = 0, 1, []
    while len(owners) < 36:
        owners += [done] * min(step, 36 - len(owners))
        done, step = done + 1, step * 2
    for page, owner in enumerate(owners):
        column, row = page % 6, page // 6
        w, h = (min(256, texels - 256 * place) * unit for place in (column, row))
        s.rect(x0 + column * 256 * unit + 1.5, y0 + row * 256 * unit + 1.5, w - 3, h - 3, ('accent', 'select')[owner % 2], 5)
        if page == 0 or owners[page - 1] != owner:
            s.text(x0 + column * 256 * unit + w / 2, y0 + row * 256 * unit + h / 2 + 5, str(owner + 1), 14, 'on' if owner % 2 == 0 else 'ink', 700, 'middle')

    s.rect(668, 0, 212, 290)
    for index, (name, bytes_per_texel) in enumerate((('Heights', 1), ('Slopes', 4))):
        top = index * 128
        size = sum(max(texels >> level, 1) ** 2 for level in range(texels.bit_length())) * bytes_per_texel
        s.head(688, top + 34, name, f'{size / 1e6:.1f} MB')
        edge, x, y = 78., 688, top + 48
        s.rect(x, y, edge, edge, 'accent' if index == 0 else 'hot', 8)
        x += edge + 5
        for _ in range(5):
            edge /= 2
            s.rect(x, y, edge, edge, 'select' if index == 0 else 'warm', min(6, edge / 3))
            y += edge + 3
    s.save('paper-engine-bake.svg')


def reads():
    pressure = .3
    s = Svg(ACROSS, 344, 'The same pressure on three papers',
            'Cross-sections 5 millimeters long of Hot press, Cold press and Rough, centered on the middle of their relief. A tip at pressure 0.3 reaches 15 micrometers below the middle. Texels that rise above that line are touched: PLACE.')
    s.rect(0, 0, ACROSS, 344)
    left, right, unit, texels = 160, 768, .86, 62
    pitch, limit = (right - left) / texels, -50 * pressure
    shares = []
    s.text(856, 30, 'touched', 14, anchor='end')
    for name, middle, at in (('Hot press', 60, 500), ('Cold press', 146, 510), ('Rough', 266, 505)):
        heights, relief = baked(name, 300, at, texels, 1)
        whole = baked(name, 0, 0, 700, 700)[0]
        shares.append(((whole - .5) * relief > limit).mean())
        microns = (heights[0] - .5) * relief
        floor = middle + .5 * relief * unit + 8
        tops = {True: '', False: ''}
        for index, value in enumerate(microns):
            x, top = left + index * pitch, middle - value * unit
            tops[bool(value > limit)] += rounded(box(x + .8, top, pitch - 1.6, floor - top), 2.5)
            if value > limit:
                tops['tip'] = tops.get('tip', '') + rounded(box(x + .8, top, pitch - 1.6, 5.5), 2.5)
        for key, tone in ((True, 'mid'), (False, 'mid'), ('tip', 'hot')):
            if tops.get(key):
                s.add(f'<path d="{tops[key]}" {paint(tone)}/>')
        s.path(f'M{left - 6} {middle - limit * unit:.1f}H{right + 6}', 'accent', width=2.5, dash='1 6')
        s.label(24, middle + 1, name)
        s.text(24, middle + 20, f'{relief:.0f} µm', 14)
        s.text(856, middle + 6, f'{100 * shares[-1]:.0f}%', 17, 'ink', 700, 'end')
    s.text_alt = s.text_alt.replace('PLACE', ', '.join(f'{100 * share:.0f}%' for share in shares))
    s.save('paper-engine-reads.svg')


def light():
    s = Svg(ACROSS, 340, 'Slope to shade',
            'Left, a cross-section of Cold press lit from the left. Slopes that face the light rise above one and slopes that face away fall below it by the same amount. Right, the same paper at 100, 50, 25 and 12 percent zoom, where the averaged slopes flatten.')
    s.rect(0, 0, 520, 340)
    count, left, right = 60, 28, 492
    pitch = (right - left) / count
    heights = baked('Cold press', 299, 640, count + 2, 3)[0]
    shade = lit([part[0] for part in slopes('Cold press', 300, 641, count, 1)], 1, 180)
    line = [(left + (i + .5) * pitch, 112 - (heights[1, i + 1] - .5) * 104) for i in range(count)]
    s.add(f'<path d="{polyline(line)}V180H{line[0][0]:.1f}Z" {paint("well")}/>')
    s.path(polyline(line), 'ink', width=2.5)
    s.arrow(f'M{left} 24L{left + 44} 44', 'hot')
    s.text(left + 56, 40, 'light', 15)
    zero, gain = 276, 200
    for i, value in enumerate(shade):
        rise = (value - 1) * gain
        if abs(rise) > .8:
            s.rect(left + i * pitch + .8, zero - max(rise, 0), pitch - 1.6, abs(rise), 'hot' if rise > 0 else 'accent', 2)
    s.path(f'M{left} {zero}H{right}', 'soft', width=1.5)
    s.math(left, 216, '*S* = 1 − *V*(*s* · *l*)', 17)
    s.rect(540, 0, 340, 340)
    cells = 50
    shown = np.stack(slopes('Cold press', 200, 200, cells * 8, cells * 8))
    for level in range(4):
        x, y = 556 + level % 2 * 158, 16 + level // 2 * 158
        field(s, x, y, 3, gray(lit(shown[:, :cells, :cells], 4)), f'zoom-{level}', levels=12)
        s.badge(x + 8, y + 116, 58, f'{100 / 2 ** level:.0f}%', 'card')
        shown = (shown[:, ::2, ::2] + shown[:, 1::2, ::2] + shown[:, ::2, 1::2] + shown[:, 1::2, 1::2]) / 4
    s.save('paper-engine-light.svg')


def cover():
    s = Svg(ACROSS, 256, 'Paint over the paper',
            'Three strips of the same lit canvas with paint whose coverage grows from left to right. At 100 percent the texture shows through all the paint, at 50 percent half as strongly under full paint, and at 0 percent it disappears where the paint is opaque.')
    s.rect(0, 0, ACROSS, 256)
    side, columns, rows = 4, 184, 14
    left, top, step = 24, 44, 66
    wide = columns * side
    shade = lit(slopes('Canvas', 200, 200, columns, rows), 3)
    alpha = smoothstep(.12, .88, (np.arange(columns) + .5) / columns)
    stop = paint('hot').split('"')[1]
    s.defs.append('<linearGradient id="paint">' + ''.join(f'<stop offset="{(i + .5) / columns:.3f}" stop-color="{stop}" stop-opacity="{alpha[i]:.2f}"/>'
                                                          for i in range(0, columns, 8)) + '</linearGradient>')
    s.math(left, 30, '*α* = 0', 16)
    s.math(left + wide, 30, '*α* = 1', 16, 'end')
    s.math(856, 30, '*T*', 16, 'end')
    for index, through in enumerate((1, .5, 0)):
        y = top + index * step
        final = 1 - (1 - shade) * (1 - alpha * (1 - through))
        outline = rounded(box(left, y, wide, rows * side), 12)
        s.add(f'<path d="{outline}" {paint("paper")}/><path d="{outline}" fill="url(#paint)"/>')
        field(s, left, y, side, 1 - displayed(final), f'cover-{index}', levels=14, ground='none')
        s.text(856, y + 34, f'{100 * through:.0f}%', 17, 'ink', 700, 'end')
    s.save('paper-engine-cover.svg')


if __name__ == '__main__':
    for draw in (surfaces, period, bake, reads, light, cover):
        draw()

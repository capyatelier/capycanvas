import math

import numpy as np

from kit import Svg, paint, rounded, box

PAGE = 256
SLOTS = 16
EPSILON = 2.0 ** -23


def polyline(points):
    return 'M' + 'L'.join(f'{x:.2f} {y:.2f}' for x, y in points)


def quad(s, points, fill='none', stroke='none', width=1.5, opacity=1, radius=2):
    s.shape(points, fill, radius, stroke, width, opacity)


def squares(s, places, side, tone, round_by=3, opacity=1):
    span = side - round_by
    d = ''.join(f'M{x + round_by / 2:.4g} {y + round_by / 2:.4g}h{span:.4g}v{span:.4g}h{-span:.4g}z' for x, y in places)
    extra = f' opacity="{opacity}"' if opacity != 1 else ''
    s.add(f'<path d="{d}" {paint(tone, tone)} stroke-width="{round_by}" stroke-linejoin="round"{extra}/>')


def tent(d):
    return np.maximum(0, 1 - np.abs(d))


def catmull_rom(d):
    d = np.abs(d)
    return np.where(d < 1, 1.5 * d ** 3 - 2.5 * d ** 2 + 1, np.where(d < 2, -.5 * d ** 3 + 2.5 * d ** 2 - 4 * d + 2, 0))


def lanczos(d):
    return np.where(np.abs(d) < 3, np.sinc(d) * np.sinc(d / 3), 0)


def resample(samples, position, clamp):
    base = math.floor(position)
    taps = np.arange(base - 2, base + 4)
    weights = lanczos(position - taps)
    values = samples[taps]
    result = float((weights * values).sum() / weights.sum())
    return min(max(result, values[2:4].min()), values[2:4].max()) if clamp else result


def kernels():
    s = Svg(880, 280, 'Interpolation kernels', 'Weights of the bilinear, Catmull-Rom and Lanczos kernels, and an enlarged edge with and without the clamp.')
    s.rect(0, 0, 420, 280)
    s.head(20, 34, 'Weights')
    left, base, unit, tall = 210, 218, 62, 146
    s.path(f'M{left - 3 * unit} {base}H{left + 3 * unit}', 'pale', width=1.5)
    for tick in range(-3, 4):
        s.text(left + tick * unit, base + 38, str(tick).replace('-', '−'), 14, 'soft', anchor='middle')
        s.path(f'M{left + tick * unit} {base}v5', 'pale', width=1.5)
    offsets = np.linspace(-3, 3, 241)
    for kernel, tone, reach in ((tent, 'mid', 1), (catmull_rom, 'ink', 2), (lanczos, 'accent', 3)):
        inside = offsets[np.abs(offsets) <= reach]
        s.path(polyline([(left + d * unit, base - tall * float(kernel(d))) for d in inside]), tone, width=2.5)
    s.text(276, 96, 'Bilinear', 15, 'soft', 600)
    s.text(276, 122, 'Catmull-Rom', 15, 'ink', 600)
    s.text(276, 148, 'Lanczos-3', 15, 'accent', 600)

    s.rect(440, 0, 440, 280)
    s.head(460, 34, 'Edge')
    samples = np.array([.12] * 7 + [.86] * 6 + [.45] * 7)
    first, last = 3.5, 15.5
    x0, step, low, high = 466, 388 / (last - first), 236, 172
    place = lambda p, v: (x0 + (p - first) * step, low - high * v)
    positions = np.linspace(first, last, 481)
    s.path(polyline([place(p, resample(samples, p, False)) for p in positions]), 'hot', width=2.5)
    s.path(polyline([place(p, resample(samples, p, True)) for p in positions]), 'accent', width=2.5)
    for index in range(4, 16):
        s.dot(*place(index, samples[index]), 4.5, 'ink')
    s.text(604, 186, 'Lanczos-3', 15, 'hot', 600)
    s.text(604, 212, 'Clamped', 15, 'accent', 600)
    s.save('transforms-kernels.svg')


class Affine:
    def __init__(self, matrix, shift):
        self.matrix, self.shift = np.array(matrix), np.array(shift)

    def __call__(self, point):
        return self.matrix @ np.array(point) + self.shift


def footprint(inverse, region, support):
    x0, y0, x1, y1 = region
    corners = []
    for x in (x0, x1):
        for y in (y0, y1):
            value = inverse((x, y))
            error = 4 * EPSILON * (np.abs(inverse.matrix) @ np.abs([x, y]) + np.abs(inverse.shift))
            corners += [value - error, value + error]
    corners = np.array(corners)
    return np.floor(corners.min(0) - support), np.ceil(corners.max(0) + support)


def pages(low, high, extent):
    low = np.clip(low, 0, extent)
    high = np.clip(high, 0, extent)
    if (high <= low).any():
        return set()
    first, last = (low // PAGE).astype(int), ((high - 1) // PAGE).astype(int)
    return {(x, y) for x in range(first[0], last[0] + 1) for y in range(first[1], last[1] + 1)}


def split_point(start, end):
    middle = start + (end - start) // 2
    lower = middle // PAGE * PAGE
    options = [b for b in (lower, lower + PAGE) if start < b < end]
    return min(options, key=lambda b: abs(b - middle)) if options else middle


def split(inverse, start, extent, support):
    pending, jobs = [start], []
    while pending:
        region = pending.pop()
        x0, y0, x1, y1 = region
        required = pages(np.array([x0, y0]), np.array([x1, y1]), extent) | pages(*footprint(inverse, region, support), extent)
        if len(required) <= SLOTS:
            jobs.append((region, required))
        elif x1 - x0 >= y1 - y0:
            middle = split_point(x0, x1)
            pending += [(middle, y0, x1, y1), (x0, y0, middle, y1)]
        else:
            middle = split_point(y0, y1)
            pending += [(x0, middle, x1, y1), (x0, y0, x1, middle)]
    return jobs


def splitting():
    s = Svg(880, 360, 'Splitting a transform', 'An output block split into jobs. The highlighted job reads a tilted area of the source that touches at most 16 pages.')
    extent = np.array([3072, 2048])
    angle, scale = math.radians(-24), .42
    turn = np.array([[math.cos(angle), math.sin(angle)], [-math.sin(angle), math.cos(angle)]]) / scale
    center = np.array([1500., 1110.])
    inverse = Affine(turn, center - turn @ np.array([1290., 760.]))
    block = (1024, 512, 1536, 1024)
    jobs = split(inverse, block, extent, 3)
    chosen = max(range(len(jobs)), key=lambda i: (len(jobs[i][1]), jobs[i][0][0] == 1280))
    print('jobs', [(region, len(required)) for region, required in jobs], 'chosen', chosen)

    s.rect(0, 0, 330, 360)
    s.head(20, 34, 'Output', '512 px')
    unit = 278 / 512
    for index, ((x0, y0, x1, y1), required) in enumerate(jobs):
        live = index == chosen
        x, y = 26 + (x0 - block[0]) * unit, 58 + (y0 - block[1]) * unit
        s.rect(x + 2, y + 2, (x1 - x0) * unit - 4, (y1 - y0) * unit - 4, 'accent' if live else 'well', 8)
        s.text(x + (x1 - x0) * unit / 2, y + (y1 - y0) * unit / 2 + 5, f'{len(required)} pages' if live else str(len(required)), 15, 'on' if live else 'soft', 700, 'middle')

    s.rect(350, 0, 530, 360)
    s.head(370, 34, 'Source pages', '256 px')
    side = 40.5
    left, top = 372, 58 - side * 1
    region, required = jobs[chosen]
    shown = [(x, y) for x in range(12) for y in range(1, 8)]
    for x, y in shown:
        live = (x, y) in required
        s.rect(left + x * side + 1.5, top + y * side + 1.5, side - 3, side - 3, 'select' if live else 'well', 7)
    for index, ((x0, y0, x1, y1), _) in enumerate(jobs):
        corners = [inverse(p) / PAGE * side + (left, top) for p in ((x0, y0), (x1, y0), (x1, y1), (x0, y1))]
        if index != chosen:
            quad(s, corners, 'none', 'mid', 1.5)
    x0, y0, x1, y1 = region
    quad(s, [inverse(p) / PAGE * side + (left, top) for p in ((x0, y0), (x1, y0), (x1, y1), (x0, y1))], 'accent', 'accent', 2, .55)
    s.save('transforms-split.svg')


def quad_homography(width, height, corners):
    rows, values = [], []
    for (x, y), (u, v) in zip(((0, 0), (width, 0), (width, height), (0, height)), corners):
        rows += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        values += [u, v]
    return np.append(np.linalg.solve(np.array(rows, float), np.array(values, float)), 1).reshape(3, 3)


def through(matrix, point):
    x, y, w = matrix @ np.array([*point, 1.])
    return np.array([x / w, y / w])


def steps(inverse, point):
    x, y, w = inverse @ np.array([*point, 1.])
    source = np.array([x / w, y / w])
    return source, (inverse[:2, 0] - source * inverse[2, 0]) / w, (inverse[:2, 1] - source * inverse[2, 1]) / w


def tap_count(vector):
    return int(min(max(math.floor(np.hypot(*vector) + .5), 1), 16))


def perspective():
    s = Svg(880, 330, 'Perspective sampling', 'A plane in perspective. Pixels nearer the horizon cover a longer footprint in the source and take more taps along it.')
    corners = [(330, 0), (620, 0), (960, 640), (0, 640)]
    forward = quad_homography(1600, 2400, corners)
    inverse = np.linalg.inv(forward)
    inverse /= inverse[2] @ np.array([480, 640, 1])
    unit = .385
    left, top = 25, 60

    s.rect(0, 0, 420, 330)
    s.head(20, 34, 'Output')
    place = lambda p: np.array([left + p[0] * unit, top + p[1] * unit])
    columns, rows = 8, 12
    for row in range(rows):
        for column in range(columns):
            cell = [(column, row), (column + 1, row), (column + 1, row + 1), (column, row + 1)]
            quad(s, [place(through(forward, (x * 200, y * 200))) for x, y in cell], 'mid' if (row + column) % 2 else 'pale', radius=1.5)
    pixels = [(475.5, 590.5), (590.5, 180.5), (410.5, 38.5)]
    views = [steps(inverse, pixel) for pixel in pixels]
    for index, pixel in enumerate(pixels):
        x, y = place(pixel)
        s.dot(x, y, 12, 'accent')
        s.text(x, y + 5, str(index + 1), 14, 'on', 700, 'middle')

    s.rect(440, 0, 440, 330)
    s.head(460, 34, 'Source')
    cell = 13.5
    centers = [(500, 168), (610, 168), (770, 168)]
    sizes = [(4, 4), (7, 11), (12, 16)]
    for index, ((source, dx, dy), (cx, cy), (nx, ny)) in enumerate(zip(views, centers, sizes)):
        counts = tap_count(dx), tap_count(dy)
        print('pixel', pixels[index], 'source', source.round(1), 'dx', dx.round(2), 'dy', dy.round(2), 'taps', counts)
        x0, y0 = cx - nx * cell / 2, cy - ny * cell / 2
        squares(s, [(x0 + i * cell + .75, y0 + j * cell + .75) for i in range(nx) for j in range(ny)], cell - 1.5, 'well')
        shape = [np.array([cx, cy]) + cell * (a * dx + b * dy) for a, b in ((-.5, -.5), (.5, -.5), (.5, .5), (-.5, .5))]
        quad(s, shape, 'select', 'accent', 2, .8, 2)
        for i in range(counts[0]):
            for j in range(counts[1]):
                s.dot(*(np.array([cx, cy]) + cell * (((i + .5) / counts[0] - .5) * dx + ((j + .5) / counts[1] - .5) * dy)), 2.4, 'accent')
        s.dot(cx - 30, 303, 12, 'accent')
        s.text(cx - 30, 308, str(index + 1), 14, 'on', 700, 'middle')
        s.text(cx - 10, 308, f'{counts[0]} × {counts[1]}', 15, 'ink', 600)
    s.save('transforms-perspective.svg')


def bernstein(t):
    u = 1 - t
    return np.array([u ** 3, 3 * u * u * t, 3 * u * t * t, t ** 3])


def coons_interior(b):
    result = {}
    for i0, j0, i1, j1 in ((0, 0, 1, 1), (3, 0, 2, 1), (0, 3, 1, 2), (3, 3, 2, 2)):
        far_i, far_j = 3 - i0, 3 - j0
        result[i1, j1] = (-4 * b(i0, j0) + 6 * b(i1, j0) + 6 * b(i0, j1) - 2 * b(far_i, j0) - 2 * b(i0, far_j)
                          + 3 * b(far_i, j1) + 3 * b(i1, far_j) - b(far_i, far_j)) / 9
    return result


class Mesh:
    def __init__(self, cells, low, high):
        self.cells = cells
        side = 3 * cells + 1
        along = np.linspace(0, 1, side)
        low, high = np.array(low, float), np.array(high, float)
        self.net = np.array([[low + (high - low) * (u, v) for u in along] for v in along])

    def move(self, points, delta):
        deltas = np.zeros_like(self.net)
        for i, j in points:
            if 0 <= i < len(deltas) and 0 <= j < len(deltas):
                deltas[j, i] = delta
        self.net = self.net + deltas
        for cj in range(self.cells):
            for ci in range(self.cells):
                for (i, j), shift in coons_interior(lambda i, j: deltas[3 * cj + j, 3 * ci + i]).items():
                    self.net[3 * cj + j, 3 * ci + i] += shift

    def move_node(self, column, row, delta):
        i, j = 3 * column, 3 * row
        self.move([(i, j), (i - 1, j), (i + 1, j), (i, j - 1), (i, j + 1)], delta)

    def at(self, u, v):
        cells = [min(int(value * self.cells), self.cells - 1) for value in (u, v)]
        s, t = u * self.cells - cells[0], v * self.cells - cells[1]
        patch = self.net[3 * cells[1]:3 * cells[1] + 4, 3 * cells[0]:3 * cells[0] + 4]
        return np.einsum('j,i,jik->k', bernstein(t), bernstein(s), patch)

    def subdivisions(self, tolerance):
        net = self.net
        length = lambda v: float(np.hypot(v[..., 0], v[..., 1]).max())
        across = length(net[:, 2:] - 2 * net[:, 1:-1] + net[:, :-2])
        down = length(net[2:] - 2 * net[1:-1] + net[:-2])
        twist = 6.75 * length(net[1:, 1:] - net[1:, :-1] - net[:-1, 1:] + net[:-1, :-1]) / tolerance
        counts = np.maximum(np.sqrt(2.25 * np.array([across, down]) / tolerance), 1)
        if counts.prod() < twist:
            counts *= math.sqrt(twist / counts.prod())
        return np.clip(np.ceil(counts), 1, 64).astype(int)


def inside_triangle(points, a, b, c):
    cross = lambda p, q, r: (q[0] - p[0]) * (r[..., 1] - p[1]) - (q[1] - p[1]) * (r[..., 0] - p[0])
    area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    if abs(area) < 1e-9:
        return np.zeros(points.shape[:-1], bool), None
    weights = np.stack([cross(b, c, points), cross(c, a, points), cross(a, b, points)], -1) / area
    return (weights >= 0).all(-1), weights


def mesh():
    s = Svg(880, 330, 'Mesh warp', 'A bent control net is cut into triangles, which are drawn into a texture of source positions. Where the mesh folds, the later triangle wins.')
    warp = Mesh(3, (38, 74), (242, 278))
    warp.move_node(1, 1, (92, 14))
    warp.move_node(1, 2, (28, -10))
    warp.move_node(3, 0, (6, -14))
    warp.move_node(0, 3, (-10, 12))
    warp.move_node(2, 3, (6, -16))
    warp.move_node(2, 0, (4, 14))
    for index, title in enumerate(('Net', 'Triangles', 'Source positions')):
        s.rect(index * 300, 0, 280, 330)
        s.head(index * 300 + 20, 34, title)

    smooth = np.linspace(0, 1, 61)
    for line in range(4):
        s.path(polyline([warp.at(u, line / 3) for u in smooth]), 'mid', width=2)
        s.path(polyline([warp.at(line / 3, v) for v in smooth]), 'mid', width=2)
    for i, j in ((2, 3), (4, 3), (3, 2), (3, 4)):
        s.path(polyline([warp.net[3, 3], warp.net[j, i]]), 'hot', width=1.5)
        s.dot(*warp.net[j, i], 4, 'hot')
    for row in range(4):
        for column in range(4):
            s.dot(*warp.net[3 * row, 3 * column], 5.5, 'hot' if (row, column) == (1, 1) else 'accent')

    counts = warp.subdivisions(8)
    print('steps per patch', counts)
    grid = [np.linspace(0, 1, 3 * count + 1) for count in counts]
    vertices = np.array([[warp.at(u, v) for u in grid[0]] for v in grid[1]])
    sources = np.array([[(u, v) for u in grid[0]] for v in grid[1]])
    shift = np.array([300, 0])
    rows, columns = vertices.shape[:2]
    triangles = [[(j, i), *rest] for j in range(rows - 1) for i in range(columns - 1)
                 for rest in (((j, i + 1), (j + 1, i + 1)), ((j + 1, i + 1), (j + 1, i)))]
    outlines = ['M' + 'L'.join(f'{x + 300:.4g} {y:.4g}' for x, y in (vertices[c] for c in triangle)) + 'z' for triangle in triangles]
    s.add(f'<g {paint("accent", "accent")} fill-opacity=".2" stroke-width=".8" stroke-linejoin="round">'
          + ''.join(f'<path d="{outline}"/>' for outline in outlines) + '</g>')

    pixel = 5
    xs = np.arange(24, 258, pixel) + pixel / 2
    ys = np.arange(48, 306, pixel) + pixel / 2
    centers = np.stack(np.meshgrid(xs, ys), -1)
    position = np.full(centers.shape, np.nan)
    layers = np.zeros(centers.shape[:2], int)
    for triangle in triangles:
        covered, weights = inside_triangle(centers, *[vertices[c] for c in triangle])
        if weights is not None and covered.any():
            position[covered] = weights[covered] @ np.array([sources[c] for c in triangle])
            layers[covered] += 1
    tones = {(0, 0): 'select', (0, 1): 'accent', (1, 0): 'warm', (1, 1): 'hot'}
    drawn = {tone: [] for tone in tones.values()}
    for row in range(len(ys)):
        for column in range(len(xs)):
            if layers[row, column]:
                u, v = position[row, column]
                tone = tones[int(layers[row, column] > 1), (int(u * 6 - 1e-9) + int(v * 6 - 1e-9)) % 2]
                drawn[tone].append((600 + xs[column] - pixel / 2 + .25, ys[row] - pixel / 2 + .25))
    for tone, places in drawn.items():
        squares(s, places, pixel - .5, tone, 1.5)
    s.save('transforms-mesh.svg')


def stretch(inverse):
    square = inverse @ inverse.T
    values, vectors = np.linalg.eigh(square)
    return vectors @ np.diag(np.maximum(np.sqrt(values), 1)) @ vectors.T, np.sqrt(values)[::-1]


def objects():
    s = Svg(880, 330, 'Object layer sampling', 'Left, a tent stretched over the texels one output pixel covers. Right, the same pixel read with four taps from a reduced level while the object moves.')
    turn = math.radians(28)
    direction = np.array([[math.cos(turn), -math.sin(turn)], [math.sin(turn), math.cos(turn)]])
    inverse = direction @ np.diag([6.2, 1.9]) @ direction.T @ np.array([[math.cos(.2), -math.sin(.2)], [math.sin(.2), math.cos(.2)]])
    kernel, singular = stretch(inverse)
    level = min(max(round(math.log2(max(singular[1], 1))), 1), 8)
    print('singular', singular.round(2), 'level', level, 'kernel', kernel.round(2))
    query = np.array([10.35, 5.8])
    unit, columns, rows = 19, 20, 12
    for card, title in ((0, 'Settled'), (450, 'Moving')):
        s.rect(card, 0, 430, 330)
        s.head(card + 20, 34, title)
    outline = [query + kernel @ np.array(c) for c in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    pixel = [query + inverse @ np.array(c) / 2 for c in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    left = np.array([25, 60])
    solve = np.linalg.inv(kernel)
    texels = [(x, y) for x in range(columns) for y in range(rows)]
    squares(s, [left + np.array(p) * unit + 1 for p in texels], unit - 2, 'well', 5)
    weights = {p: float(tent(solve @ (np.array(p) + .5 - query)).prod()) for p in texels}
    used = [p for p in texels if weights[p] > 0]
    for x, y in used:
        s.shape(box(*(left + np.array([x, y]) * unit + 1), unit - 2, unit - 2), 'accent', 4, opacity=round(.12 + .88 * weights[x, y], 2))
    print('texels', len(used))
    quad(s, [left + p * unit for p in outline], 'none', 'accent', 2)
    quad(s, [left + p * unit for p in pixel], 'none', 'hot', 2)
    s.math(25, 314, '*w* = tent(*r_{x}*) · tent(*r_{y}*)')

    left = np.array([475, 60])
    size = 2 ** level
    reduced = query / size - .5
    base = np.floor(reduced).astype(int)
    fraction = reduced - base
    for x in range(columns // size):
        for y in range(rows // size):
            place = left + np.array([x, y]) * unit * size
            s.rect(place[0] + 1, place[1] + 1, unit * size - 2, unit * size - 2, 'well', 6)
            near = np.array([x, y]) - base
            if ((near >= 0) & (near <= 1)).all():
                weight = float(np.where(near == 1, fraction, 1 - fraction).prod())
                s.shape(box(place[0] + 1, place[1] + 1, unit * size - 2, unit * size - 2), 'accent', 6, opacity=round(.12 + .88 * weight, 2))
    quad(s, [left + p * unit for p in pixel], 'none', 'hot', 2)
    s.math(475, 314, 'level = round(log_{2} *s_{min}*)')
    s.save('transforms-objects.svg')


if __name__ == '__main__':
    kernels()
    splitting()
    perspective()
    mesh()
    objects()

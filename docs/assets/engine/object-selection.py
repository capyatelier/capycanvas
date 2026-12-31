import math

import numpy as np

from kit import Svg, paint

WIDTH = 880
FIRST_BIAS = '''06866555555455 68776555555456 98776555555555 97666554555555 87666555454455 76655444454445 76655444444555
76555554444444 76655444444454 75655444444455 75555444444455 76655444444456 76655545554566 67655444444454'''.split()


def cells(s, x0, y0, pitch, chosen, tone, gap=1, corner=2.5, opacity=1):
    flat = pitch - gap - 2 * corner
    turn = lambda x, y: f'q{x[0]:.3g} {x[1]:.3g} {y[0]:.3g} {y[1]:.3g}'
    one = (f'h{flat:.3g}' + turn((corner, 0), (corner, corner)) + f'v{flat:.3g}' + turn((0, corner), (-corner, corner))
           + f'h{-flat:.3g}' + turn((-corner, 0), (-corner, -corner)) + f'v{-flat:.3g}' + turn((0, -corner), (corner, -corner)) + 'z')
    parts = [f'M{x0 + x * pitch + gap / 2 + corner:.1f} {y0 + y * pitch + gap / 2:.1f}{one}' for y, x in np.argwhere(chosen)]
    if parts:
        s.add(f'<path d="{"".join(parts)}" {paint(tone)}{f" fill-opacity=\"{opacity}\"" if opacity != 1 else ""}/>')


def line(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def contour(field, level, x0, y0, pitch):
    height, width = field.shape
    parts = []
    crossing = lambda a, b: (level - a) / (b - a)
    for y in range(height - 1):
        for x in range(width - 1):
            a, b, c, d = field[y, x], field[y, x + 1], field[y + 1, x + 1], field[y + 1, x]
            ends = []
            if (a > level) != (b > level):
                ends.append((x + crossing(a, b), y))
            if (b > level) != (c > level):
                ends.append((x + 1, y + crossing(b, c)))
            if (d > level) != (c > level):
                ends.append((x + crossing(d, c), y + 1))
            if (a > level) != (d > level):
                ends.append((x, y + crossing(a, d)))
            for (ax, ay), (bx, by) in zip(ends[::2], ends[1::2]):
                parts.append(f'M{x0 + (ax + .5) * pitch:.1f} {y0 + (ay + .5) * pitch:.1f}L{x0 + (bx + .5) * pitch:.1f} {y0 + (by + .5) * pitch:.1f}')
    return ''.join(parts)


def network():
    s = Svg(WIDTH, 474, 'The selection network', 'Top, the picture encoder shrinks a view of S by S pixels to S over 16 squared cells of 256 numbers. Below, the decoder turns that reading and the stroke into four maps of S over 4 squared cells, with two links from finer encoder stages.')
    s.rect(0, 0, WIDTH, 218)
    s.head(24, 36, 'Picture encoder', 'once per view')
    middle = 118
    stages = [(76, 16, 118, '*S*²', '3', 'mid'), (250, 26, 88, '(*S*/4)²', '64', 'accent'), (382, 38, 62, '(*S*/8)²', '128', 'accent'),
              (510, 44, 38, '(*S*/16)²', '160', 'accent'), (652, 72, 38, '(*S*/16)²', '320', 'accent'), (796, 60, 38, '(*S*/16)²', '256', 'accent')]
    for index, (x, w, h, grid, channels, tone) in enumerate(stages):
        s.rect(x - w / 2, middle - h / 2, w, h, tone, 8)
        s.math(x, 200, f'{grid} × {channels}', 14, 'middle')
        if index:
            before = stages[index - 1]
            s.arrow(f'M{before[0] + before[1] / 2 + 8} {middle}H{x - w / 2 - 6}')
    for x, value in ((250, 'conv ×2'), (382, 'attention ×2'), (510, 'attention ×6'), (652, 'attention ×2')):
        s.text(x, 64, value, 14, 'soft', 400, 'middle')

    s.rect(0, 238, WIDTH, 236)
    s.head(24, 274, 'Decoder', 'once per stroke')
    low = 344
    answer = [(76, 88, '4 guesses', None), (250, 88, '(*S*/4)² × 32', 22), (382, 62, '(*S*/8)² × 64', 30)]
    for shift in range(4):
        s.rect(76 - 41 + shift * 9, low - 41 + shift * 5, 56, 67, ('warm', 'warm', 'warm', 'hot')[shift], 8, 'card', 2)
    s.text(76, 422, '4 guesses', 14, 'soft', 400, 'middle')
    for x, h, label, w in answer[1:]:
        s.rect(x - w / 2, low - h / 2, w, h, 'mid', 8)
        s.math(x, 422, label, 14, 'middle')
    s.rect(706, low - 28, 150, 56, 'ink', 14)
    s.text(781, low + 5, 'two-way ×2', 15, 'card', 600, 'middle')
    s.arrow(f'M796 212V{low - 36}', 'accent')
    for x, h in ((250, 88), (382, 62)):
        s.arrow(f'M{x} 212V{low - h / 2 - 8}', 'accent')
    s.arrow(f'M698 {low}H407')
    s.text(552, low - 12, '×2', 14, 'soft', 400, 'middle')
    s.arrow(f'M359 {low}H269')
    s.text(314, low - 12, '×2', 14, 'soft', 400, 'middle')
    s.arrow(f'M231 {low}H121')
    entries = [(438, 118, 'points'), (566, 118, 'painted'), (694, 162, 'selected so far')]
    for x, w, name in entries:
        s.badge(x, 426, w, name, 'warm')
    s.path('M497 426V404H753V426', 'hot')
    s.path('M625 426V404', 'hot')
    s.arrow(f'M781 404V{low + 36}', 'hot')
    s.path('M753 404H781', 'hot')
    s.save('object-selection-network.svg')


def attention():
    s = Svg(WIDTH, 300, 'Attention in windows', 'Left, a grid of 40 by 40 cells is covered by nine windows of 14 by 14 cells. A cell looks at the whole window it is in. Middle, a learned number is added for each row and column distance. Right, eight cells are multiplied with four rows of weights at once.')
    s.rect(0, 0, 292, 300)
    s.head(20, 34, 'Windows', '14² cells')
    x0, y0, pitch = 26, 54, 5.4
    rows, columns = np.mgrid[:42, :42]
    real = (rows < 40) & (columns < 40)
    own = (rows // 14 == 1) & (columns // 14 == 1)
    cells(s, x0, y0, pitch, real & ~own & ((rows // 14 + columns // 14) % 2 == 1), 'pale', .8, 1.4)
    cells(s, x0, y0, pitch, real & ~own & ((rows // 14 + columns // 14) % 2 == 0), 'mid', .8, 1.4)
    cells(s, x0, y0, pitch, ~real, 'well', .8, 1.4)
    cells(s, x0, y0, pitch, own, 'accent', .8, 1.4)
    s.rect(x0 + 18 * pitch - 1.5, y0 + 22 * pitch - 1.5, pitch + 3, pitch + 3, 'hot', 3)

    s.rect(308, 0, 262, 300)
    s.head(328, 34, 'Bias', 'one head')
    left, top, side = 352, 74, 14.2
    strength = np.array([[int(value) for value in row] for row in FIRST_BIAS])
    for level in range(10):
        chosen = strength == level
        if chosen.any():
            cells(s, left, top, side, chosen, 'accent', 1.6, 3, round(.08 + .92 * max(0, level - 4) / 5, 2) if level else .04)
    s.math(left + 7 * side, top - 10, '|Δ*x*|', 14, 'middle')
    s.math(left - 8, top + 7 * side + 5, '|Δ*y*|', 14, 'end')

    s.rect(586, 0, 294, 300)
    s.head(606, 34, 'One dispatch')
    pitch, wx, wy = 9.8, 610, 216
    tall = wx + 16 * pitch + 14
    for block in range(4):
        cells(s, wx + block * (4 * pitch + 2) - 4, wy, pitch, np.ones((4, 4), bool), 'accent' if block == 0 else 'select', 1.6, 2.5)
        cells(s, tall, wy - 14 - (4 - block) * (4 * pitch + 2), pitch, np.ones((4, 8), bool), 'mid' if block == 0 else 'pale', 1.6, 2.5)
    cells(s, tall, wy, pitch, np.ones((4, 8), bool), 'hot', 1.6, 2.5)
    s.text(wx - 4, wy - 12, '4-bit weights', 14)
    s.text(tall + 4 * pitch, wy + 4 * pitch + 22, '8 cells', 14, 'soft', 400, 'middle')
    s.save('object-selection-attention.svg')


def covered(points, radius, side, count, fine=4):
    at = (np.arange(count * fine) + .5) * side / count / fine
    x, y = np.meshgrid(at, at)
    nearest = np.full(x.shape, np.inf)
    for (ax, ay), (bx, by) in zip(points, points[1:]):
        along = np.clip(((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2), 0, 1)
        nearest = np.minimum(nearest, np.hypot(x - ax - along * (bx - ax), y - ay - along * (by - ay)))
    return (nearest < radius).reshape(count, fine, count, fine).mean((1, 3))


def prompt():
    s = Svg(WIDTH, 300, 'From a stroke to four guesses', 'Left, a painted stroke marks the cells it covers and places a few points along its path. Middle, a short list of tokens and the grid of picture cells read from each other. Right, each of four tokens becomes weights that turn the picture grid into a guess.')
    s.rect(0, 0, 262, 300)
    s.head(20, 34, 'Stroke')
    x0, y0, side, count = 23, 58, 216, 24
    bend = [(38 + 132 * t, 150 - 74 * t + 60 * math.sin(3 * t) * t) for t in np.linspace(0, 1, 40)]
    radius = 19
    share = covered(bend, radius * .8, side, count)
    pitch = side / count
    cells(s, x0, y0, pitch, share <= .3, 'pale', 1.4, 2.5)
    cells(s, x0, y0, pitch, share > .3, 'hot', 1.4, 2.5)
    path = np.array(bend)
    lengths = np.r_[0, np.cumsum(np.hypot(*np.diff(path, axis=0).T))]
    number = int(np.clip(round(lengths[-1] / max(1.5 * radius, side / 20)) + 1, 2, 5))
    for at in (np.arange(number) + .5) / number * lengths[-1]:
        x, y = (np.interp(at, lengths, path[:, axis]) for axis in (0, 1))
        s.dot(x0 + x, y0 + y, 6.5, 'card')
        s.dot(x0 + x, y0 + y, 4, 'ink')

    s.rect(278, 0, 324, 300)
    s.head(298, 34, 'Two-way layer', '×2')
    tokens = ['accent'] + ['hot'] * 4 + ['ink'] * number + ['mid']
    top, step = 60, 18.4
    for index, tone in enumerate(tokens):
        s.rect(318, top + index * step, 62, 13, tone, 5)
    middle = top + len(tokens) * step / 2 - 3
    cells(s, 470, middle - 56, 14, np.ones((8, 8), bool), 'select', 2, 3.5)
    s.text(349, 286, 'tokens', 14, 'soft', 400, 'middle')
    s.text(526, 286, 'picture cells', 14, 'soft', 400, 'middle')
    s.arrow(f'M462 {middle - 16}H390', 'accent')
    s.arrow(f'M390 {middle + 16}H462', 'hot')

    s.rect(618, 0, 262, 300)
    s.head(638, 34, 'Guess')
    s.math(638, 66, '*M_{g}* = *w_{g}* · *U*', 17)
    grid = 48
    y, x = np.mgrid[:grid, :grid] / (grid - 1) * 2 - 1
    turn = np.arctan2(y, x)
    whole = np.hypot(x * 1.05, y * 1.25) < .78 + .1 * np.sin(3 * turn + .6)
    part = np.hypot((x + .12) * 1.6, (y - .05) * 1.9) < .72 + .06 * np.sin(4 * turn)
    small = np.hypot((x + .2) * 2.6, (y - .12) * 3) < .8
    odd = whole & (x < .35)
    for index, shape in enumerate((odd, small, part, whole)):
        left, high = 638 + (index % 2) * 113, 84 + (index // 2) * 100
        s.rect(left, high, 107, 94, 'well', 12)
        coarse = shape.reshape(16, 3, 16, 3).mean((1, 3)) > .5
        cells(s, left + 9.5, high + 3, 5.5, coarse, 'hot' if index == 3 else 'mid', .8, 1.6)
    s.save('object-selection-prompt.svg')


def subject(x, y):
    turn = np.arctan2(y - 1180, x - 2500)
    return np.hypot((x - 2500) / 1.18, y - 1180) < 420 + 46 * np.sin(3 * turn + .9) + 26 * np.sin(5 * turn)


def views():
    s = Svg(WIDTH, 344, 'Choosing a view', 'Left, a page with squares around a stroke, each half as wide as the last. Right, the same subject in three of the views: tiny cells for the whole page, whole in the second, and cut off in the third.')
    s.rect(0, 0, 420, 344)
    s.head(20, 34, 'Views', 'around the stroke')
    page = 4096, 2900
    scale, x0, y0 = 380 / 4096, 20, 52
    s.rect(x0, y0, page[0] * scale, page[1] * scale, 'well', 12)
    points = []
    for angle in np.linspace(-math.pi, math.pi, 160, endpoint=False):
        reach = np.linspace(200, 800, 1201)
        inside = subject(2500 + reach * math.cos(angle), 1180 + reach * math.sin(angle))
        far = reach[inside].max()
        points.append((2500 + far * math.cos(angle), 1180 + far * math.sin(angle)))
    s.path(line(*zip(*((x0 + x * scale, y0 + y * scale) for x, y in points))) + 'Z', 'none', 'mid', 0)
    stroke = [(2300, 1230), (2420, 1200), (2560, 1215)]
    s.path(line(*zip(*((x0 + x * scale, y0 + y * scale) for x, y in stroke))), 'hot', width=7)
    middle = (2430, 1214)
    squares = []
    side = 2048
    while side > max(160, 1.4 * 340):
        place = math.floor(side / 16 + .5)
        corner = [int(np.clip(math.floor((at - side / 2) / place + .5) * place, 0, whole - side)) for at, whole in zip(middle, page)]
        squares.append((*corner, side))
        side //= 2
    for index, (x, y, side) in enumerate(squares):
        s.rect(x0 + x * scale, y0 + y * scale, side * scale, side * scale, 'none', 10, 'accent', 2.5)

    outline = np.array(points)
    low, high = np.minimum(outline.min(0), (2300 - 60, 1200 - 60)), outline.max(0)
    span = (high - low).max()
    margin = max(.2 * span, (160 - span) / 2)
    corner, lengths = low - margin, high - low + 2 * margin
    size = min(768, max(384, math.ceil(max(lengths) / 16) * 16))
    looks = [('Page', (0, 0), page, 640), ('Quarter', squares[1][:2], (1024, 1024), 384), ('Last', corner, lengths, size)]
    closeup, zoom_at = 260, (2430 - 130, 1590 - 130)
    for index, (name, (x, y), (w, h), size) in enumerate(looks):
        left = 436 + index * 150
        s.rect(left, 0, 144, 344)
        s.text(left + 16, 34, name, 16, 'ink', 700)
        fit, frame = 112 / max(w, h), 112
        fx, fy = left + 16 + (frame - w * fit) / 2, 52 + (frame - h * fit) / 2
        s.rect(fx, fy, w * fit, h * fit, 'well', 10)
        shown = [(min(max(px, x), x + w), min(max(py, y), y + h)) for px, py in points]
        s.path(line(*zip(*((fx + (px - x) * fit, fy + (py - y) * fit) for px, py in shown))) + 'Z', 'none', 'mid' if index != 2 else 'hot', 0)
        if index == 1:
            cut = [py for px, py in points if px > x + w]
            s.path(f'M{fx + w * fit - 2} {fy + (min(cut) - y) * fit + 5:.1f}V{fy + (max(cut) - y) * fit - 5:.1f}', 'hot', width=4)
        cell = max(w, h) / (size / 4)
        first = [math.ceil((at - origin) / cell) for at, origin in zip(zoom_at, (x, y))]
        number = int(closeup / cell)
        across = x + (first[0] + np.arange(number) + .5) * cell
        down = y + (first[1] + np.arange(number) + .5) * cell
        pitch = 112 / number
        inside = subject(*np.meshgrid(across, down))
        gap = min(1.4, pitch * .2)
        cells(s, left + 16, 184, pitch, ~inside, 'pale', gap, pitch * .22)
        cells(s, left + 16, 184, pitch, inside, 'hot' if index == 2 else 'mid', gap, pitch * .22)
        s.text(left + 72, 322, f'{cell:.0f} px cells', 14, 'soft', 400, 'middle')
    s.save('object-selection-views.svg')


def to_lab(rgb):
    linear = np.where(rgb <= .04045, rgb / 12.92, ((rgb + .055) / 1.055) ** 2.4)
    xyz = linear @ np.array([[.4124, .2126, .0193], [.3576, .7152, .1192], [.1805, .0722, .9505]]) / (.9505, 1, 1.089)
    f = np.where(xyz > .008856, np.cbrt(xyz), 7.787 * xyz + 16 / 116)
    return np.stack([116 * f[..., 1] - 16, 500 * (f[..., 0] - f[..., 1]), 200 * (f[..., 1] - f[..., 2])], -1)


def grown(area, reach):
    height, width = area.shape
    padded = np.pad(area, reach)
    result = np.zeros_like(area)
    for dy in range(-reach, reach + 1):
        for dx in range(-reach, reach + 1):
            if dx * dx + dy * dy <= reach * reach:
                result |= padded[reach + dy:reach + dy + height, reach + dx:reach + dx + width]
    return result


def smooth(values, spread):
    reach = math.ceil(3 * spread)
    kernel = np.exp(-.5 * (np.arange(-reach, reach + 1) / spread) ** 2)
    kernel /= kernel.sum()
    for axis in (0, 1):
        values = np.apply_along_axis(lambda row: np.convolve(np.pad(row, reach, 'edge'), kernel, 'valid'), axis, values)
    return values


class Edge:
    LINKS = ((0, 1, 1), (1, 0, 1), (1, 1, .7071), (1, -1, .7071))

    def __init__(self):
        self.side, self.cell, rho = 120, 5, 5
        y, x = np.mgrid[:self.side, :self.side] + .5
        self.true = y > 58 + 17 * np.sin(x / 19 + .4) + 7 * np.sin(x / 7.3)
        noise = np.random.default_rng(3).normal(0, .018, (self.side, self.side, 3))
        shade = (x / self.side * .1)[..., None]
        band = (np.abs(y - 88 - 10 * np.sin(x / 26)) < 4)[..., None]
        ours = np.array([.80, .44, .22]) - .16 * band
        picture = np.where(self.true[..., None], ours, np.array([.42, .52, .60])) + shade + noise
        self.picture = np.clip(picture, 0, 1)
        blurred = smooth(self.true.astype(float), 4.5)
        shifted = np.pad(blurred, ((3, 0), (2, 0)), 'edge')[:-3, :-2]
        count = self.side // self.cell
        self.map = 16 * (shifted.reshape(count, self.cell, count, self.cell).mean((1, 3)) - .5)
        at = np.clip((np.arange(self.side) + .5) / self.cell - .5, 0, count - 1)
        rows = np.stack([np.interp(at, np.arange(count), row) for row in self.map])
        self.guess = np.stack([np.interp(at, np.arange(count), column) for column in rows.T], 1)
        chosen = self.guess > 0
        self.open = grown(chosen, rho) & grown(~chosen, rho)
        inside, outside = chosen & ~self.open, ~chosen & ~self.open
        ring = grown(self.open, 4 * rho)
        bins = np.minimum((self.picture * 16).astype(int), 15)
        shares = [self.histogram(bins[ring & area]) for area in (inside, outside)]
        ours, theirs = (share[tuple(np.moveaxis(bins, -1, 0))] for share in shares)
        color = np.clip(np.log((ours + 2e-4) / (theirs + 2e-4)), -3, 3)
        self.evidence = .075 * np.clip(self.guess, -6, 6) + .075 * color
        lab = to_lab(self.picture)
        lab = np.stack([smooth(lab[..., axis], .6) for axis in range(3)], -1)
        self.links = []
        for down, right, weight in self.LINKS:
            other = np.roll(lab, (-down, -right), (0, 1))
            strength = weight * (.02 + 1 / (1 + ((lab - other) ** 2).sum(-1) / 81))
            if down:
                strength[-1] = 0
            strength[:, -1 if right > 0 else 0] *= 0 if right else 1
            self.links.append(strength)
        self.solved = self.solve(np.where(self.open, self.evidence > 0, inside).astype(float))

    @staticmethod
    def histogram(values):
        shares = np.zeros((16,) * 3)
        np.add.at(shares, tuple(values.T), 1)
        kernel = np.exp(-np.arange(-2, 3) ** 2 / 2)
        for axis in range(3):
            shares = np.apply_along_axis(np.convolve, axis, shares, kernel / kernel.sum(), 'same')
        return shares / len(values)

    def solve(self, chosen, step=.2886):
        ahead, flows = chosen.copy(), [np.zeros_like(chosen) for _ in self.LINKS]
        for _ in range(80):
            change = self.evidence.copy()
            for index, (down, right, _) in enumerate(self.LINKS):
                touches = self.open | np.roll(self.open, (-down, -right), (0, 1))
                flow = flows[index] + step * (np.roll(ahead, (-down, -right), (0, 1)) - ahead)
                flows[index] = np.where(touches, np.clip(flow, -self.links[index], self.links[index]), flows[index])
                change += flows[index] - np.roll(flows[index], (down, right), (0, 1))
            settled = np.where(self.open, np.clip(chosen + step * change, 0, 1), chosen)
            ahead, chosen = 2 * settled - chosen, settled
        return chosen


def edge():
    e = Edge()
    s = Svg(WIDTH, 304, 'From the map to the edge', 'Left, a coarse map of cells with its zero line. Middle, links between neighboring pixels, thin where the color changes, and the line that cuts them. Right, the solved line lies on the edge of the object while the line of the map is several pixels away.')
    for index, name in enumerate(('Map', 'Links', 'Cut')):
        s.rect(index * 300, 0, 280, 304)
        s.head(index * 300 + 20, 34, name)
    size, y0 = 240, 48
    pitch = size / 24
    for low, high, tone, opacity in ((-9, -4, 'pale', .6), (-4, 0, 'pale', 1), (0, 4, 'accent', .45), (4, 9, 'accent', 1)):
        cells(s, 20, y0, pitch, (e.map > low) & (e.map <= high), tone, 1.4, 2.5, opacity)
    s.path(contour(e.guess, 0, 20, y0, size / e.side), 'ink', width=2.5)

    top, left, count = 34, 62, 17
    pitch = size / count
    spot = lambda y, x: (320 + (x + .5) * pitch, y0 + (y + .5) * pitch)
    for (down, right, _), strengths in zip(e.LINKS, e.links):
        for level, (low, high) in enumerate(((0, .2), (.2, .5), (.5, .8), (.8, 2))):
            parts = []
            for y in range(count - down):
                for x in range(max(0, -right), count - max(0, right)):
                    if low <= strengths[top + y, left + x] / _ < high:
                        (ax, ay), (bx, by) = spot(y, x), spot(y + down, x + right)
                        parts.append(f'M{ax:.1f} {ay:.1f}L{bx:.1f} {by:.1f}')
            if parts:
                s.path(''.join(parts), 'mid', width=(.5, 1, 2, 3)[level], opacity=(.5, .7, .8, 1)[level])
    window = e.solved[top:top + count, left:left + count]
    s.path(contour(window, .5, 320, y0, pitch), 'hot', width=3)

    pitch = size / e.side
    rows = [(x, np.argmax(e.true[:, x])) for x in range(e.side)]
    s.path(f'M620 {y0 + size}' + ''.join(f'L{620 + (x + .5) * pitch:.1f} {y0 + y * pitch:.1f}' for x, y in rows) + f'L{620 + size} {y0 + size}Z', 'none', 'select', 0)
    s.path(contour(e.guess, 0, 620, y0, pitch), 'mid', width=2.5)
    s.path(contour(e.solved, .5, 620, y0, pitch), 'hot', width=3)
    wrong = lambda area: np.abs(area.sum(0) - e.true.sum(0))[4:-4]
    print('mean distance in px: map', wrong(e.guess > 0).mean().round(2), 'solved', wrong(e.solved > .5).mean().round(2), 'between', ((e.solved > .01) & (e.solved < .99)).sum(), 'open', e.open.sum())
    s.save('object-selection-edge.svg')


def training():
    s = Svg(WIDTH, 288, 'Training labels, loss points and rounding', 'Left, the teacher answers three times along a line across an edge. The label is the middle answer, and where the answers differ the trust drops. Middle, loss is sampled densely on the outline and thinly elsewhere. Right, a weight is rounded to one of sixteen steps.')
    for index, name in enumerate(('Label', 'Loss points', '4 bits')):
        s.rect(index * 300, 0, 280, 288)
        s.head(index * 300 + 20, 34, name)
    at = np.linspace(0, 1, 121)
    looks = [1 / (1 + np.exp(-(at - middle) * steep)) for middle, steep in ((.3, 40), (.34, 26), (.52, 30))]
    middle, trust = np.median(looks, 0), 1 - (np.max(looks, 0) - np.min(looks, 0))
    x, up = 20 + 240 * at, lambda value, base, height: base - value * height
    for look in looks:
        s.path(line(x, up(look, 158, 100)), 'mid', width=2)
    s.path(line(x, up(middle, 158, 100)), 'accent', width=3.5)
    s.path(line(x, up(trust, 262, 70)) + 'L260 262L20 262Z', 'none', 'warm', 0)
    s.path(line(x, up(trust, 262, 70)), 'hot', width=2.5)
    s.text(256, 82, 'median', 14, 'ink', 400, 'end')
    s.text(256, 246, 'trust', 14, 'ink', 400, 'end')

    turn = np.linspace(0, 2 * math.pi, 240, endpoint=False)
    reach = 74 + 12 * np.sin(3 * turn + .5) + 7 * np.sin(5 * turn)
    ox, oy = 440 + 1.15 * reach * np.cos(turn), 164 + .92 * reach * np.sin(turn)
    s.path(line(ox, oy) + 'Z', 'none', 'select', 0)
    rng = np.random.default_rng(8)
    for px, py in zip(rng.uniform(326, 554, 42), rng.uniform(56, 266, 42)):
        s.dot(px, py, 2.6, 'mid')
    for pick in rng.choice(240, 84, replace=False):
        s.dot(ox[pick], oy[pick], 2.8, 'hot')

    weight = np.linspace(-10, 10, 401)
    rounded_weight = np.floor(np.clip(weight, -8, 7) + .5)
    px = lambda value: 740 + value * 12
    py = lambda value: 160 - value * 12.4
    s.path(line(px(weight), py(weight)), 'mid', width=2)
    steps = []
    for first in range(-10, 11):
        level = max(-8, min(7, first))
        steps += [(max(-10, first - .5), level), (min(10, first + .5), level)]
    s.path('M' + 'L'.join(f'{px(a):.1f} {py(b):.1f}' for a, b in steps), 'accent', width=3)
    s.math(px(7) - 40, py(7) - 8, '7*s*', 15, 'end')
    s.math(px(-8) + 44, py(-8) + 6, '−8*s*', 15)
    s.save('object-selection-training.svg')


def outlines():
    s = Svg(WIDTH, 270, 'The outline map in the lasso', 'Left, the training target is a narrow peak on the outline. Right, the cost of each column in one row of the strip: by color alone the cheapest column is a strong line inside the object, with the map it is the outline.')
    s.rect(0, 0, 330, 270)
    s.head(20, 34, 'Target')
    s.rect(346, 0, 534, 270)
    s.head(366, 34, 'Cost across the line')
    d = np.linspace(-6, 6, 241)
    x = 165 + d * 24
    s.rect(165 - 1.5 * 24, 56, 72, 160, 'warm', 8)
    s.path(line(x, 212 - 146 * np.exp(-(d / .8) ** 2 / 2)), 'hot', width=3)
    for at in (-4, 0, 4):
        s.text(165 + at * 24, 244, f'{at} px'.replace('-', '−') if at else '0', 14, 'soft', 400, 'middle')
    reach = 16
    column = np.arange(-reach, reach + 1)
    strength = 3 + 34 * np.exp(-((column + 9) / 1.6) ** 2) + 15 * np.exp(-((column - 4) / 1.8) ** 2)
    marks = .02 + .6 * np.exp(-((column - 4) / 1.5) ** 2) + .04 * np.exp(-((column + 9) / 1.5) ** 2)
    trust = min(1, marks.max() / .3)
    share = np.minimum(1, marks / max(marks.max(), .15))
    away = np.abs(column) / reach
    alone = 1 - np.minimum(1, strength / strength.max()) + .5 * away ** 2 + .02
    guided = strength * (1 - trust + trust * share ** 2)
    seen = (1 - .8 * trust) * np.minimum(1, guided / guided.max()) + .8 * trust * share
    helped = 1 - seen + (.5 + .5 * trust) * away ** 2 + .02
    assert column[alone.argmin()] == -9 and column[helped.argmin()] == 4
    px, py = 613 + column * 15.2, lambda cost: 238 - cost * 88
    s.path('M613 56V244', 'pale', width=2)
    s.path(line(px, py(alone)), 'mid', width=2.5)
    s.path(line(px, py(helped)), 'hot', width=3)
    s.dot(px[alone.argmin()], py(alone.min()), 6, 'mid')
    s.dot(px[helped.argmin()], py(helped.min()), 6, 'hot')
    s.text(px[alone.argmin()], py(alone.min()) + 24, 'color', 14, 'soft', 400, 'middle')
    s.text(px[helped.argmin()] + 14, py(helped.min()) + 5, 'color + map', 14, 'ink', 400)
    s.save('object-selection-outlines.svg')


if __name__ == '__main__':
    network()
    attention()
    prompt()
    views()
    edge()
    training()
    outlines()

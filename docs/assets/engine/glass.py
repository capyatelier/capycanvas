import math

import numpy as np

from kit import Svg, paint, rounded, box

WIDTH = 880
OFFSET, LEVELS = 3.4, 3
REACH, PADDING, SLACK, MOTION_SLACK = 58, 40, 96, 48
EXPONENT = 3
RGB_TO_LMS = np.array([[.4122214708, .5363325363, .0514459929], [.2119034982, .6806995451, .1073969566], [.0883024619, .2817188376, .6299787005]])
ROOTS_TO_LAB = np.array([[.2104542553, .7936177850, -.0040720468], [1.9779984951, -2.4285922050, .4505937099], [.0259040371, .7827717662, -.8086757660]])
LMS_TO_RGB = np.array([[4.0767416621, -3.3077115913, .2309699292], [-1.2684380046, 2.6097574011, -.3413193965], [-.0041960863, -.7034186147, 1.7076147010]])
LAB_TO_ROOTS = np.array([[1, .3963377774, .2158037573], [1, -.1055613458, -.0638541728], [1, -.0894841775, -1.2914855480]])


def decode(v):
    v = np.asarray(v, float)
    return np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)


def encode(v):
    v = np.clip(np.asarray(v, float), 0, 1)
    return np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 1e-12) ** (1 / 2.4) - .055)


def swatch(encoded):
    return '#' + ''.join(f'{int(round(float(c) * 255)):02x}' for c in np.clip(encoded, 0, 1))


def oklab(encoded):
    return ROOTS_TO_LAB @ np.cbrt(RGB_TO_LMS @ decode(encoded))


def lightness(code):
    return float(oklab([code / 255] * 3)[0])


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def axes(s, x, y, w, h):
    s.path(f'M{x} {y - h}V{y}H{x + w}', 'mid', width=1.5)


def bilinear(texture, x, y):
    height, width = texture.shape
    x, y = x - .5, y - .5
    i, j = np.floor(x).astype(int), np.floor(y).astype(int)
    fx, fy = x - i, y - j
    fetch = lambda column, row: texture[np.clip(row, 0, height - 1), np.clip(column, 0, width - 1)]
    top = fetch(i, j) * (1 - fx) + fetch(i + 1, j) * fx
    return top * (1 - fy) + (fetch(i, j + 1) * (1 - fx) + fetch(i + 1, j + 1) * fx) * fy


HALF_STEP = OFFSET / 2
DOWN_TAPS = [(0, 0, 4)] + [(x * HALF_STEP, y * HALF_STEP, 1) for x in (-1, 1) for y in (-1, 1)]
UP_TAPS = [(x * HALF_STEP, y * HALF_STEP, 2) for x in (-1, 1) for y in (-1, 1)]
UP_TAPS += [(OFFSET, 0, 1), (-OFFSET, 0, 1), (0, OFFSET, 1), (0, -OFFSET, 1)]


def resample(source, factor, taps):
    height, width = (int(size * factor) for size in source.shape)
    y, x = (np.mgrid[0:height, 0:width] + .5) / factor
    return sum(weight * bilinear(source, x + dx, y + dy) for dx, dy, weight in taps) / sum(tap[2] for tap in taps)


def line_spread(size=256):
    total = np.zeros((size, size))
    y, x = np.mgrid[0:size, 0:size] + .5
    for ox in range(8):
        for oy in range(8):
            quarter = np.zeros((size // 4, size // 4))
            quarter[(size // 2 + oy) // 4, (size // 2 + ox) // 4] = 1 / 16
            result = resample(resample(quarter, .5, DOWN_TAPS), 2, UP_TAPS)
            total += bilinear(result, (x + ox) / 4, (y + oy) / 4) / 64
    return np.arange(size) - size // 2, total.sum(0)


def artwork(size):
    y, x = (np.mgrid[0:size, 0:size] + .5) / size - .5
    return (np.hypot(x + .05, y + .04) < .085).astype(float)


def texel_grid(s, left, top, side, values, gap):
    cells = len(values)
    pitch = side / cells
    for row in range(cells):
        for column in range(cells):
            x, y = left + column * pitch + gap / 2, top + row * pitch + gap / 2
            if values[row, column] < .98:
                s.rect(x, y, pitch - gap, pitch - gap, 'pale', pitch * .28)
            if values[row, column] > .02:
                s.shape(box(x, y, pitch - gap, pitch - gap), 'hot', pitch * .28, opacity=round(float(values[row, column]), 2))


def tap_marks(s, left, top, pitch, center, taps):
    for dx, dy, weight in taps:
        x, y = left + (center[0] + dx) * pitch, top + (center[1] + dy) * pitch
        s.dot(x, y, 2.6 + 1.5 * math.sqrt(weight), 'card')
        s.dot(x, y, 1.4 + 1.5 * math.sqrt(weight), 'accent')


def blur():
    s = Svg(WIDTH, 256, 'Three small passes',
            'A 64 pixel window as 16 by 16 quarter-resolution texels, 8 by 8 eighth-resolution texels and 16 by 16 blurred texels, with the five taps of the first pass and the eight of the second. A plot compares the kernel with a Gaussian of the same variance.')
    s.rect(0, 0, 568, 256)
    fine = artwork(256).reshape(64, 4, 64, 4).mean((1, 3))
    coarse = resample(fine, .5, DOWN_TAPS)
    result = resample(coarse, 2, UP_TAPS)
    side, top = 140, 62
    lefts = [24, 214, 404]
    texel_grid(s, lefts[0], top, side, fine[24:40, 24:40], 1.4)
    texel_grid(s, lefts[1], top, side, coarse[12:20, 12:20], 1.8)
    texel_grid(s, lefts[2], top, side, result[24:40, 24:40], 1.4)
    for left, name in zip(lefts, ('1/4', '1/8', '1/4')):
        s.label(left, 40, name)
    tap_marks(s, lefts[0], top, side / 16, (9, 9), DOWN_TAPS)
    tap_marks(s, lefts[1], top, side / 8, (4.25, 4.25), UP_TAPS)
    pitch = side / 16
    s.shape(box(lefts[2] + 8 * pitch, top + 8 * pitch, pitch, pitch), 'none', 2.4, 'accent', 2.4)
    for left, count in ((lefts[1], '5 taps'), (lefts[2], '8 taps')):
        s.arrow(f'M{left - 40} {top + side / 2}H{left - 9}')
        s.text(left - 25, top + side + 30, count, 14, 'soft', 400, 'middle')
    left, plot_width = 584, WIDTH - 584
    s.rect(left, 0, plot_width, 256)
    s.label(left + 20, 32, 'Kernel')
    x0, base, w, h = left + 20, 210, plot_width - 40, 146
    offsets, weights = line_spread()
    sigma = math.sqrt(4 + .5 * (HALF_STEP * 4) ** 2 + 4 / 3 * (HALF_STEP * 8) ** 2)
    seen = np.abs(offsets) <= 60
    peak = 1 / sigma / math.sqrt(2 * math.pi)
    px = x0 + w / 2 + offsets[seen] * w / 120
    s.path(f'M{x0} {base}H{x0 + w}', 'mid', width=1.5)
    shape = curve(px, base - weights[seen] / peak * h * .96)
    s.add(f'<path d="{shape}V{base}H{px[0]:.1f}Z" {paint("select")} fill-opacity=".6"/>')
    s.path(curve(px, base - np.exp(-offsets[seen] ** 2 / 2 / sigma ** 2) * h * .96), 'soft', dash='2 6')
    s.path(shape, 'accent', width=2.4)
    for value in (-40, 0, 40):
        s.path(f'M{x0 + w / 2 + value * w / 120:.1f} {base}v5', 'mid', width=1.5)
        s.text(x0 + w / 2 + value * w / 120, base + 24, f'{value} px'.replace('-', '−') if value else '0', 14, 'soft', 400, 'middle')
    s.math(left + plot_width - 20, 32, f'σ = {sigma:.1f} px', 15, 'end')
    s.save('glass-blur.svg')


def reuse():
    s = Svg(WIDTH, 300, 'What a frame recomputes',
            'Left: a stroke beside a panel. Its damage grown by 58 pixels meets the panel in one strip, which is recomputed. Right: during a pan the cached blur moves with the canvas for three frames and is recomputed on the fourth.')
    s.rect(0, 0, 400, 300)
    s.label(20, 32, 'Stroke')
    scale = .46
    glass = np.array([100., 88., 260., 404.])
    origin = np.array([20., 48.])

    def place(x0, y0, x1, y1):
        return origin[0] + x0 * scale, origin[1] + y0 * scale, (x1 - x0) * scale, (y1 - y0) * scale

    def grown(area, by):
        return area + np.array([-by, -by, by, by])

    knots = np.array([(680, 170), (600, 310), (510, 160), (400, 262)])
    t = np.linspace(0, 1, 60)[:, None]
    stroke = (1 - t) ** 3 * knots[0] + 3 * (1 - t) ** 2 * t * knots[1] + 3 * (1 - t) * t ** 2 * knots[2] + t ** 3 * knots[3]
    late = stroke[34:]
    damage = np.array([late[:, 0].min() - 14, late[:, 1].min() - 14, late[:, 0].max() + 14, late[:, 1].max() + 14])
    glass[2] = damage[0] - 26
    affected = grown(damage, REACH)
    redone = np.array([max(glass[0], affected[0]), max(glass[1], affected[1]), min(glass[2] + 2, affected[2]), min(glass[3], affected[3])])
    s.rect(*place(*grown(glass, SLACK)[[0, 1]].clip(0), *grown(glass, SLACK)[[2, 3]].clip(None, 560)), 'well', 10)
    s.rect(*place(*glass), 'select', 14 * scale * 2)
    s.rect(*place(*redone), 'hot', 5)
    s.rect(*place(*affected), 'none', 8, 'hot', 1.8)
    s.rect(*place(*damage), 'warm', 6)
    s.path(curve(*(origin[:, None] + stroke.T * scale)), 'hot', width=10)
    x, y, w, h = place(*glass)
    s.text(x + 16, y + 28, 'glass', 14, 'ink', 600)
    ax, ay, aw, ah = place(*affected)
    s.text(ax + aw, ay - 9, f'+{REACH} px', 14, 'soft', 400, 'end')
    left = 416
    s.rect(left, 0, WIDTH - left, 300)
    s.label(left + 20, 32, 'Pan')
    s.math(WIDTH - 20, 32, '*M* = *D*_{0} *D*_{t}^{−1}'.replace('^{−1}', '⁻¹'), 16, 'end')
    pitch, tile, small = 86, 78, .25
    top = 56
    glass_size = np.array([150, 500]) * small
    pan = 15
    for frame in range(5):
        x = left + 20 + frame * pitch
        fresh = frame in (0, 4)
        moved = 0 if fresh else frame * pan
        cache = glass_size + 2 * MOTION_SLACK * small
        gx, gy = x + tile / 2 - glass_size[0] / 2, top + 76 - glass_size[1] / 2
        cx, cy = gx - (MOTION_SLACK - moved) * small, gy - MOTION_SLACK * small
        s.rect(cx, cy, cache[0], cache[1], 'warm' if fresh else 'well', 8)
        for band in range(4):
            by = cy + 16 + band * 35
            s.path(f'M{cx + 10:.1f} {by + 12:.1f}L{cx + cache[0] - 10:.1f} {by:.1f}', 'hot', width=5, opacity=.55)
        s.rect(gx, gy, glass_size[0], glass_size[1], 'none', 6, 'accent', 2.2)
        s.text(x + tile / 2, top + 186, str(frame), 15, 'ink', 600, 'middle')
        s.text(x + tile / 2, top + 210, 'blur' if fresh else '', 14, 'hot', 600, 'middle')
        if not fresh:
            s.math(x + tile / 2, top + 210, '*M*', 15, 'middle')
    s.save('glass-reuse.svg')


INK = float(oklab(np.array([250, 250, 251]) / 255)[0])
SURROUND, GAP = 51, .32


def resting_curve(value):
    return np.minimum(value, INK - GAP)


def panel_curve(value):
    resting = INK - lightness(SURROUND)
    step = .0199
    toward = resting - (INK - lightness(65))
    moved = np.maximum(INK - value, GAP) - toward
    middle = resting - toward
    return INK - np.clip(moved, middle - .06, middle + .06), step


def glass_body(encoded, gap=GAP, falloff=.6):
    lab = oklab(encoded)
    base = lab[0]
    moved = min(base, INK - gap)
    ratio = moved / max(base, 1e-4)
    keep = np.clip(1 - abs(moved - base) / falloff, 0, 1) * min(ratio, 1.5) * min(.5 + .5 * ratio, 1)
    grey = moved ** 3
    reach = LMS_TO_RGB @ (LAB_TO_ROOTS @ np.array([moved, *(lab[1:] * keep)])) ** 3 - grey
    room = np.where(reach > 0, (1 - grey) / np.maximum(reach, 1e-6), grey / np.maximum(-reach, 1e-6))
    fit = room.min()
    over = max(1 - .8 * fit, 0)
    return encode(grey + reach * (1 - over * over / (over + .15 * fit)))


def tint_strength():
    for alpha in np.arange(0, 1, .001):
        if INK - lightness(alpha * SURROUND + (1 - alpha) * 255) >= GAP:
            return alpha


def contrast():
    s = Svg(WIDTH, 316, 'Lightness in, lightness out',
            'OKLab lightness of the glass against the backdrop, for white text. Contrast glass follows the identity up to 0.32 below the text and is flat above it. The tint that meets the same gap over white is a much shallower line. Swatches show both on six colors.')
    s.rect(0, 0, 400, 316)
    x0, base, side = 60, 266, 230
    axes(s, x0, base, 300, side)
    values = np.linspace(0, 1, 201)
    to_x = lambda v: x0 + np.asarray(v) * 300
    to_y = lambda v: base - np.asarray(v) * side
    s.path(f'M{x0} {to_y(INK):.1f}H{x0 + 300}', 'ink', width=2)
    s.text(x0 + 10, to_y(INK) + 20, 'text', 14, 'ink', 600)
    s.path(f'M{x0} {to_y(INK - GAP):.1f}H{x0 + 300}', 'mid', dash='2 6')
    alpha = tint_strength()
    s.path(curve(to_x(values), to_y([lightness(alpha * SURROUND + (1 - alpha) * 255 * float(encode(v ** 3))) for v in values])), 'soft', width=2.4)
    docked, _ = panel_curve(values)
    s.path(curve(to_x(values), to_y(docked)), 'accent', width=2.4, dash='7 6')
    s.path(curve(to_x(values), to_y(resting_curve(values))), 'accent', width=3.4)
    s.path(f'M{to_x(.86):.1f} {to_y(INK) + 6:.1f}V{to_y(INK - GAP) - 6:.1f}', 'hot', width=2)
    s.text(float(to_x(.86)) - 9, float(to_y(INK - GAP / 2)) + 5, '0.32', 15, 'hot', 700, 'end')
    s.math(x0 + 300, base + 28, 'backdrop *L*', 15, 'end')
    s.math(x0 - 34, base - side + 10, '*L*′', 16)
    s.text(float(to_x(.985)), float(to_y(panel_curve(np.array([1.]))[0][0])) + 20, 'panel', 14, 'accent', 600, 'end')
    s.text(float(to_x(.985)), float(to_y(.482)), 'tint', 14, 'soft', 600, 'end')
    left = 416
    s.rect(left, 0, WIDTH - left, 316)
    colors = np.array([(18, 20, 28), (28, 58, 132), (38, 128, 92), (232, 104, 40), (246, 214, 92), (255, 255, 255)]) / 255
    rows = [('Backdrop', lambda c: c), ('Tint', lambda c: alpha * SURROUND / 255 + (1 - alpha) * c), ('Glass', glass_body)]
    gap, tile_width, tile_height = 8, 48, 76
    for row, (name, body) in enumerate(rows):
        y = 24 + row * 96
        s.label(left + 20, y + tile_height / 2 + 5, name)
        for column, color in enumerate(colors):
            x = left + 112 + column * (tile_width + gap)
            s.add(f'<path d="{rounded(box(x, y, tile_width, tile_height), 12)}" fill="{swatch(body(color))}" {paint(None, "pale")}/>')
            s.add(f'<text x="{x + tile_width / 2}" y="{y + tile_height / 2 + 6}" font-size="18" font-weight="600" fill="{swatch(np.array([250, 250, 251]) / 255)}" text-anchor="middle">Aa</text>')
    s.save('glass-contrast.svg')
    return alpha


def norm(x, y, n=EXPONENT):
    return (np.abs(x) ** n + np.abs(y) ** n) ** (1 / n)


def corner_path(cx, cy, radius, extend, n=EXPONENT, start=0):
    angles = np.linspace(0, math.pi / 2, 80)
    xs, ys = np.cos(angles) ** (2 / n), np.sin(angles) ** (2 / n)
    points = [(cx - radius, cy + extend)] if extend else []
    points += [(cx - radius * x, cy - radius * y) for x, y in zip(xs, ys)]
    points += [(cx + extend, cy - radius)] if extend else []
    return 'M' + 'L'.join(f'{x:.2f} {y:.2f}' for x, y in points)


def single_pass():
    s = Svg(WIDTH, 290, 'One pass',
            'Left: a five by five grid through the corners of a panel. The covered cross is a single tap. The corner blocks and the outline are drawn with coverage. Right: a shallow blurred gradient under a tint. Rounding the blur first gives steps, and dithering once at the end follows the line.')
    s.rect(0, 0, 400, 290)
    s.label(20, 32, 'Coverage')
    x, y, w, h, radius = 100, 62, 236, 192, 46
    path = panel_outline(x, y, w, h, radius)
    s.add(f'<path d="{path}" {paint("warm")}/>')
    edge = 7
    inner = radius + 5
    s.rect(x + inner, y + edge, w - 2 * inner, h - 2 * edge, 'select', 4)
    s.rect(x + edge, y + inner, inner - edge - 2, h - 2 * inner, 'select', 4)
    s.rect(x + w - inner + 2, y + inner, inner - edge - 2, h - 2 * inner, 'select', 4)
    s.add(f'<path d="{path}" {paint("none", "hot")} stroke-width="2.2"/>')
    s.math(x + w / 2, y + h / 2 + 5, '*α* = 1', 16, 'middle')
    for px in (x - 6, x + edge - 1, x + inner - 1, x + w - inner + 1, x + w - edge + 1, x + w + 6):
        s.path(f'M{px} {y - 14}V{y + h + 14}', 'mid', width=1.3, dash='1 5')
    for py in (y - 6, y + edge - 1, y + inner - 1, y + h - inner + 1, y + h - edge + 1, y + h + 6):
        s.path(f'M{x - 14} {py}H{x + w + 14}', 'mid', width=1.3, dash='1 5')
    left = 416
    s.rect(left, 0, WIDTH - left, 290)
    s.label(left + 20, 32, 'Rounding')
    alpha, fill = .845, 67.57
    positions = np.arange(320)
    blurred = 96 + positions * 36 / 319
    exact = alpha * fill + (1 - alpha) * blurred
    noise = np.modf(52.9829189 * np.modf(positions[:, None] * .06711056 + np.arange(64)[None, :] * .00583715)[0])[0] * 2 - 1
    noise = np.sign(noise) * (1 - np.sqrt(1 - np.abs(noise)))
    early = np.round(alpha * fill + (1 - alpha) * np.round(blurred[:, None] + noise)).mean(1)
    late = np.round(exact[:, None] + noise).mean(1)
    window = np.ones(9) / 9
    smooth = lambda v: np.convolve(np.pad(v, 4, mode='edge'), window, 'valid')
    x0, base, plot_width, plot_height = left + 24, 262, WIDTH - left - 48, 196
    low, high = exact.min() - .3, exact.max() + .3
    to_x = x0 + positions * plot_width / 319
    to_y = lambda v: base - (v - low) / (high - low) * plot_height
    for code in range(math.ceil(low), math.floor(high) + 1):
        s.path(f'M{x0} {to_y(code):.1f}H{x0 + plot_width}', 'pale', width=1.5)
    s.path(curve(to_x, to_y(early)), 'soft', width=2.4)
    s.path(curve(to_x, to_y(smooth(late))), 'accent', width=3)
    s.text(WIDTH - 20, 32, '1 code per line', 14, 'soft', 400, 'end')
    s.save('glass-pass.svg')


def panel_outline(x, y, w, h, radius, n=EXPONENT):
    angles = np.linspace(0, math.pi / 2, 40)
    cos, sin = np.cos(angles) ** (2 / n) * radius, np.sin(angles) ** (2 / n) * radius
    points = [(x + radius - c, y + radius - v) for c, v in zip(cos, sin)]
    points += [(x + w - radius + c, y + radius - v) for c, v in zip(cos[::-1], sin[::-1])]
    points += [(x + w - radius + c, y + h - radius + v) for c, v in zip(cos, sin)]
    points += [(x + radius - c, y + h - radius + v) for c, v in zip(cos[::-1], sin[::-1])]
    return 'M' + 'L'.join(f'{px:.2f} {py:.2f}' for px, py in points) + 'Z'


def curvature(n, samples=4000):
    angles = np.linspace(1e-6, math.pi / 2 - 1e-6, samples)
    x, y = np.cos(angles) ** (2 / n), np.sin(angles) ** (2 / n)
    bend = (n - 1) * (x * y) ** (n - 2) / (x ** (2 * n - 2) + y ** (2 * n - 2)) ** 1.5
    length = np.concatenate([[0], np.cumsum(np.hypot(np.diff(x), np.diff(y)))])
    return length - length[-1] / 2, bend


def corners():
    s = Svg(WIDTH, 290, 'Corners',
            'Left: antialiased coverage of an 18 pixel corner with the cubic superellipse drawn over it. Middle: curvature along the corner. A circle jumps from zero to a constant, the exponent 3 curve rises from zero. Right: an inner corner and an outer one with 8 pixels of padding share a center.')
    card = 282
    lefts = [0, card + 17, 2 * card + 34]
    for left, name in zip(lefts, ('Coverage', 'Curvature', 'Nesting')):
        s.rect(left, 0, card, 290)
        s.label(left + 20, 32, name)
    radius, cells = 18, 20
    pitch = 11
    x0, y0 = lefts[0] + 31, 50
    for row in range(cells):
        for column in range(cells):
            dx, dy = radius + 1 - (column + .5), radius + 1 - (row + .5)
            if dx > 0 and dy > 0:
                distance = float(norm(dx, dy)) - radius
            else:
                distance = max(dx, dy) - radius
            coverage = min(max(.5 - distance, 0), 1)
            x, y = x0 + column * pitch, y0 + row * pitch
            if coverage < .99:
                s.rect(x + .7, y + .7, pitch - 1.4, pitch - 1.4, 'well', 3)
            if coverage > .01:
                s.shape(box(x + .7, y + .7, pitch - 1.4, pitch - 1.4), 'accent', 3, opacity=round(coverage, 2))
    center = x0 + (radius + 1) * pitch, y0 + (radius + 1) * pitch
    s.path(corner_path(*center, radius * pitch, pitch), 'hot', width=2.4)
    x0, base, plot_width, plot_height = lefts[1] + 20, 262, card - 40, 206
    span, top = 1.25, 2.7
    to_x = lambda v: x0 + (np.asarray(v) + span) / (2 * span) * plot_width
    to_y = lambda v: base - np.asarray(v) / top * plot_height
    s.path(f'M{x0} {base}H{x0 + plot_width}', 'mid', width=1.5)
    for n, tone, width, dash in ((2, 'soft', 2.2, None), (4, 'soft', 2.2, '2 6'), (3, 'accent', 3.2, None)):
        length, bend = curvature(n) if n > 2 else (np.linspace(-math.pi / 4, math.pi / 4, 50), np.ones(50))
        xs = np.concatenate([[-span, length[0]], length[::20] if n > 2 else length, [length[-1], span]])
        ys = np.concatenate([[0, 0], bend[::20] if n > 2 else bend, [0, 0]])
        s.path(curve(to_x(xs), to_y(ys)), tone, width=width, dash=dash)
    s.math(float(to_x(-math.pi / 4)) - 6, float(to_y(1)) + 1, '*n* = 2', 14, 'end')
    s.math(float(to_x(.3)) + 8, float(to_y(1.5)) + 2, '3', 15)
    s.math(float(to_x(.16)) + 6, float(to_y(2.35)) + 2, '4', 15)
    scale = 7.2
    inner, padding = 18, 8
    cx, cy = lefts[2] + 34 + (inner + padding) * scale, 56 + (inner + padding) * scale
    extend = 18
    for size, tone in ((inner + padding, 'select'), (inner, 'accent')):
        r = size * scale
        d = corner_path(cx, cy, r, extend)
        s.add(f'<path d="{d}L{cx + extend} {cy + extend}Z" {paint(tone)}/>')
    s.dot(cx, cy, 4, 'on')
    outer, near = (inner + padding) * scale, inner * scale
    s.path(f'M{cx - outer + 5:.1f} {cy}H{cx - near - 5:.1f}', 'ink', width=1.8)
    s.text(cx - (outer + near) / 2, cy - 9, '8', 15, 'ink', 700, 'middle')
    k = 2 ** (-1 / EXPONENT)
    a, b = outer * k - 4, near * k + 4
    s.path(f'M{cx - a:.1f} {cy - a:.1f}L{cx - b:.1f} {cy - b:.1f}', 'ink', width=1.8)
    s.text(cx - (a + b) / 2 + 10, cy - (a + b) / 2 - 6, '9', 15, 'ink', 700)
    s.save('glass-corners.svg')


blur()
reuse()
print('tint', contrast())
single_pass()
corners()

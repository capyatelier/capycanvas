import math

import numpy as np

from kit import Svg, paint

WIDTH = 880
LUMA = np.array([.2126, .7152, .0722])
BASIS = np.array([[.0242014, .0058148, .0105688, .3059982, .9260437], [.0220395, .6094957, .9608113, .6835389, .0594970], [.9537591, .3846895, .0286199, .0104629, .0144593]])
WEIGHT = np.array([[.0382149, -.1241112, -.2177113, .3307818, .9728257], [-.0754528, .1190480, .8992253, .0988971, -.0417175], [1.0052110, .1139055, -.0685363, -.0364070, -.0141732]])
LMS = np.array([[.4122214708, .5363325363, .0514459929], [.2119034982, .6806995451, .1073969566], [.0883024619, .2817188376, .6299787005]])
LAB = np.array([[.2104542553, .7936177850, -.0040720468], [1.9779984951, -2.4285922050, .4505937099], [.0259040371, .7827717662, -.8086757660]])
GOLDEN_ANGLE = 2.39996323


def axes(s, x, y, w, h, x_name='', y_name=''):
    s.path(f'M{x} {y - h}V{y}H{x + w}', 'mid', width=1.5)
    if x_name:
        s.math(x + w, y + 24, x_name, 15, 'end')
    if y_name:
        s.math(x + 12, y - h + 8, y_name, 15)


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def cell(s, x, y, w, h, tone, r=3, opacity=1):
    extra = f' fill-opacity="{opacity:.2f}"' if opacity < .995 else ''
    s.add(f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{r}" {paint(tone)}{extra}/>')


def encode(v):
    v = np.clip(v, 0, 1)
    return np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 1e-12) ** (1 / 2.4) - .055)


def decode(v):
    v = np.asarray(v, float)
    return np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)


def swatch(linear):
    return '#' + ''.join(f'{round(float(v) * 255):02x}' for v in encode(linear))


def disc_kernel(radius, step):
    offsets = np.arange(-int(radius / step), int(radius / step) + 1) * step
    chord = np.sqrt(np.maximum(1 - (offsets / radius) ** 2, 0))
    return chord / chord.sum()


def blended(values, amount, radius, step):
    kernel = disc_kernel(radius, step)
    padded = np.pad(values, len(kernel) // 2, mode='edge')
    return (1 - amount) * values + amount * np.convolve(padded, kernel, 'valid')


def trace():
    s = Svg(WIDTH, 290, 'One backtrace', 'A pixel sums six contact motions into one displacement and averages a disc there. One such pass spreads an edge as far as 24 short ones.')
    s.rect(0, 0, 290, 290)
    side, gap, left, top = 80, 5, 20, 20
    for row in range(3):
        for column in range(3):
            s.rect(left + column * (side + gap), top + row * (side + gap), side, side, 'select' if row == column == 1 else 'well', 9)
    scale = side / 256
    start = np.array([left + side + gap + 26, top + side + gap + 45])
    lead = math.radians(14)
    steps = 128 / 6 * scale
    points = [start]
    for index in range(6):
        turn = lead + math.radians(5) * (index - 2.5)
        points.append(points[-1] - steps * np.array([math.cos(turn), math.sin(turn)]))
    end, radius = points[-1], 112 * scale
    s.dot(*end, radius, 'accent', .16)
    s.path(f'M{end[0] - radius:.1f} {end[1]:.1f}a{radius} {radius} 0 1 1 {2 * radius} 0a{radius} {radius} 0 1 1 {-2 * radius} 0Z', 'accent', width=1.5)
    for index in range(12):
        reach, angle = radius * math.sqrt((index + .5) / 12), index * GOLDEN_ANGLE + .7
        s.dot(end[0] + reach * math.cos(angle), end[1] + reach * math.sin(angle), 2.6, 'accent')
    s.path(curve(*zip(*points)), 'hot', width=2.5)
    for point in points[1:]:
        s.dot(*point, 2.6, 'hot')
    s.dot(*start, 5, 'hot')
    s.math(start[0] + 11, start[1] + 6, '*x*', 17)
    s.math(end[0] - radius - 9, end[1] + 6, '*y*', 17, 'end')
    s.rect(308, 0, 572, 290)
    s.head(328, 34, 'An edge after blending')
    span, count = 1.05, 4201
    xs = np.linspace(-2, 2, count)
    step = xs[1] - xs[0]
    edge = (xs > 0).astype(float)
    dose, reach, passes = 4.0, .24, 24
    many = edge.copy()
    short = 1 - math.exp(-dose / passes)
    for _ in range(passes):
        many = blended(many, short, reach * math.sqrt(dose / passes / short), step)
    amount = 1 - math.exp(-dose)
    one = blended(edge, amount, reach * math.sqrt(dose / amount), step)
    fixed = blended(edge, amount, reach, step)
    variance = lambda v: float(np.sum(np.gradient(v) * xs ** 2))
    assert abs(variance(one) - variance(many)) < 1e-3 * variance(many)
    x0, y0, w, h = 338, 256, 512, 176
    keep = np.abs(xs) <= span
    sx = x0 + w * (xs[keep] + span) / (2 * span)
    s.path(f'M{x0} {y0}H{x0 + w}', 'mid', width=1.5)
    s.path(curve(sx[::12], y0 - h * many[keep][::12]), 'pale', width=10)
    s.path(curve(sx[::12], y0 - h * fixed[keep][::12]), 'mid', width=2, dash='2 6')
    s.path(curve(sx[::12], y0 - h * one[keep][::12]), 'accent', width=2.5)
    s.text(850, 34, 'one pass', 15, 'accent', 600, 'end')
    s.text(770, 34, '24 passes', 15, 'soft', 600, 'end')
    s.text(x0 + w * .62, y0 - 22, 'one pass, fixed radius', 14, 'soft')
    s.save('blending-trace.svg')


def bilinear(image, x, y):
    x, y = np.clip(x, 0, image.shape[1] - 1.001), np.clip(y, 0, image.shape[0] - 1.001)
    left, top = np.floor(x).astype(int), np.floor(y).astype(int)
    fx, fy = (x - left)[..., None], (y - top)[..., None]
    upper = image[top, left] * (1 - fx) + image[top, left + 1] * fx
    lower = image[top + 1, left] * (1 - fx) + image[top + 1, left + 1] * fx
    return upper * (1 - fy) + lower * fy


def carried_load(diameters, size=64, radius=32, spacing=.04, pull=.87, flow=.7, hardness=.6):
    height, reach = 2 * radius + 8, int((diameters + 1.6) * 2 * radius)
    edge, middle = int(1.05 * 2 * radius), height / 2
    ys, xs = np.mgrid[0:height, 0:reach] + .5
    canvas = np.zeros((height, reach, 2))
    canvas[..., 0], canvas[..., 1] = (xs < edge) & (ys < middle), (xs < edge) & (ys > middle)
    grid = (np.arange(size) + .5) / size * 2 - 1
    u, v = np.meshgrid(grid, grid)
    tip = lambda d: (lambda q: q * q * (3 - 2 * q))(np.clip((1 - d) / (1 - hardness), 0, 1))
    contact = tip(np.hypot(u, v))[..., None]
    held, paint_load = contact[..., 0] > 0, None
    kept = pull ** (spacing / .4)
    start = edge - radius
    for index in range(round(diameters / spacing) + 1):
        cx = start + index * spacing * 2 * radius
        under = bilinear(canvas, cx + u * radius - .5, middle + v * radius - .5)
        paint_load = under if paint_load is None else paint_load + (under - paint_load) * contact * (1 - kept)
        lx, ly = (xs - cx) / radius, (ys - middle) / radius
        laid = bilinear(paint_load, (lx + 1) * size / 2 - .5, (ly + 1) * size / 2 - .5)
        weight = (tip(np.hypot(lx, ly)) * flow)[..., None]
        old, new = canvas.sum(-1, keepdims=True), laid.sum(-1, keepdims=True)
        alpha = old + weight * np.maximum(new - old, 0)
        share = np.clip(weight * new / np.maximum(alpha, 1e-6), 0, 1)
        straight = canvas / np.maximum(old, 1e-6) * (1 - share) + laid / np.maximum(new, 1e-6) * share
        canvas = np.where(old > 1e-5, straight, laid / np.maximum(new, 1e-6)) * alpha
    trail = canvas[:, edge:].sum(-1)[radius // 2: height - radius // 2].mean(0)
    return paint_load, held, trail, 2 * radius


def load():
    s = Svg(WIDTH, 286, 'The load', 'A tip picks up two paints and turns. Each side keeps its paint because the load turns with the tip.')
    s.rect(0, 0, 380, 286)
    s.head(20, 34, 'Canvas')
    lane, cx, cy, bend = 27, 196, 116, 88
    s.rect(24, cy + bend - 2 * lane - 10, 108, 2 * lane + 10, 'accent', 12)
    s.rect(24, cy + bend, 108, 2 * lane + 10, 'hot', 12)
    path = [(132 + (cx - 132) * t, cy + bend, 0.0) for t in np.linspace(0, 1, 9)]
    path += [(cx + bend * math.sin(a), cy + bend * math.cos(a), -math.degrees(a)) for a in np.linspace(0, math.pi / 2, 19)[1:]]
    path += [(cx + bend, cy - t, -90.0) for t in np.linspace(0, 34, 6)[1:]]
    length = sum(math.hypot(xb - xa, yb - ya) for (xa, ya, _), (xb, yb, _) in zip(path, path[1:]))
    paints, held, trail, unit = carried_load(length / (4 * lane))
    assert trail[:int((length / (4 * lane) - .5) * unit)].min() > .99
    end_x, end_y, _ = path[-1]
    laid = [(110, cy + bend, 0.0), *path]
    for side, tone in ((-1, 'accent'), (1, 'hot')):
        rim = [(x + side * 2 * lane * math.cos(math.radians(turn + 90)), y + side * 2 * lane * math.sin(math.radians(turn + 90))) for x, y, turn in laid]
        spine = curve(*zip(*[(x, y) for x, y, _ in reversed(laid)]))[1:]
        s.path(f'{curve(*zip(*rim))}A{2 * lane} {2 * lane} 0 0 {int(side < 0)} {end_x:.1f} {end_y - 2 * lane:.1f}L{spine}Z', 'none', tone)
    for x, y, turn in (path[0], path[17], path[-1]):
        s.add(f'<g transform="translate({x:.1f} {y:.1f}) rotate({turn:.1f})">')
        s.rect(-54, -54, 108, 108, 'none', 8, 'ink', 2)
        s.path('M-54 0H54', 'ink', width=1.5, dash='3 5')
        s.add('</g>')
    s.rect(398, 0, 218, 286)
    s.head(418, 34, 'Load')
    pitch, x0, y0 = 11, 419, 66
    for row in range(16):
        for column in range(16):
            block = (slice(row * 4, row * 4 + 4), slice(column * 4, column * 4 + 4))
            x, y = x0 + column * pitch, y0 + row * pitch
            cell(s, x, y, pitch - 1.5, pitch - 1.5, 'well')
            if held[block].mean() >= .5:
                first, second = paints[block].mean((0, 1))
                cell(s, x, y, pitch - 1.5, pitch - 1.5, 'hot' if second > first else 'accent', opacity=first + second)
    s.rect(634, 0, 246, 286)
    s.head(654, 34, 'Cell', '8 bytes')
    names = (('*r*', 16, 'select'), ('*g*', 16, 'select'), ('*b*', 16, 'select'), ('', 1, 'hot'), ('*a*', 15, 'select'))
    x = 654
    for name, bits, tone in names:
        width = {16: 45, 15: 42, 1: 9}[bits]
        s.rect(x, 66, width, 38, tone, 7)
        if name:
            s.math(x + width / 2, 91, name, 16, 'middle')
            s.text(x + width / 2, 124, str(bits), 14, 'soft', 400, 'middle')
        x += width + 5
    held_x = 654 + 3 * 50 + 4.5
    s.path(f'M{held_x} 109V140', 'hot', width=1.5)
    s.text(held_x, 158, 'held', 14, 'ink', 400, 'middle')
    s.label(654, 200, 'Seven loads')
    for index in range(7):
        s.rect(654 + index * 29, 216, 24, 24, ('accent', 'accent', 'accent', 'hot', 'well', 'well', 'well')[index], 6)
    s.text(654 + 41, 262, 'stamps', 14, 'soft', 400, 'middle')
    s.text(654 + 99, 262, 'next', 14, 'soft', 400, 'middle')
    s.text(654 + 157, 262, 'blur', 14, 'soft', 400, 'middle')
    s.save('blending-load.svg')


def exchange_shares(fresh, kept, steps):
    now = kept ** steps
    return fresh * (1 - now) / (1 - kept), now


def exchange():
    pull = .87
    fresh = 1 - .8 * pull
    kept = (1 - fresh) * pull
    s = Svg(WIDTH, 270, 'Exchange by distance', 'Shares of the load after 0.04, 0.12 and 0.4 diameters, and the color carried past a patch at three spacings, which fall on one curve.')
    s.rect(0, 0, 400, 270)
    s.head(20, 34, 'One stamp')
    hold = (1 - fresh) * pull
    for row, travel in enumerate((.04, .12, .4)):
        now_fresh, now_kept = exchange_shares(fresh, kept, travel / .4)
        displaced = now_fresh * hold
        shares = ((now_kept, 'select'), (1 - now_kept - now_fresh + displaced, 'accent'), (now_fresh - displaced, 'hot'))
        y, x = 62 + row * 48, 78
        s.math(66, y + 23, f'{travel:g} *D*', 15, 'end')
        for share, tone in shares:
            width = 296 * share
            s.rect(x, y, max(width - 4, 3), 34, tone, 7)
            x += width
    for x, tone, name in ((78, 'select', 'kept'), (166, 'accent', 'from the canvas'), (312, 'hot', 'fresh')):
        s.rect(x, 226, 14, 14, tone, 4)
        s.text(x + 21, 238, name, 14, 'ink')
    s.rect(418, 0, 462, 270)
    s.head(438, 34, 'Old color left in the load')
    x0, y0, w, h, far = 448, 224, 402, 166, 2.0
    share = lambda n: kept ** n / (kept ** n + fresh * (1 - kept ** n) / (1 - kept))
    travel = np.linspace(0, far, 121)
    sx, sy = lambda d: x0 + w * d / far, lambda v: y0 - h * v
    axes(s, x0, y0, w, h)
    s.path(curve(sx(travel), sy(share(travel / .4))), 'hot', width=2.5)
    dense = np.arange(0, 21) * .04
    s.path(curve(sx(dense), sy(share(dense / .04))), 'mid', width=2, dash='2 6')
    for spacing, radius in ((.4, 7), (.12, 4.2), (.04, 2.4)):
        for d in np.arange(0, far + 1e-6, spacing):
            premultiplied, alpha = 1.0, 1.0
            for _ in range(round(d / spacing)):
                f, k = exchange_shares(fresh, kept, spacing / .4)
                premultiplied, alpha = k * premultiplied, k * alpha + f
            value = premultiplied / alpha
            assert abs(value - share(d / .4)) < 1e-9
            s.dot(sx(d), sy(value), radius, 'hot', .3 if spacing == .4 else .55 if spacing == .12 else 1)
    s.text(sx(1.02), sy(.52), 'by distance', 15, 'hot', 600)
    s.text(sx(.3), sy(.1), 'by stamp', 15, 'soft', 600)
    for tick in (1, 2):
        s.math(sx(tick), y0 + 22, f'{tick} *D*', 15, 'middle')
    s.save('blending-exchange.svg')


def balanced_site(x, y, stride):
    while stride > 1:
        a = (y ^ (x >> 1) ^ (y >> 1) ^ (y >> 3) ^ (x >> 7) ^ (y >> 7) ^ (x >> 15)) & 1
        b = (x ^ y ^ (x >> 1) ^ (x >> 3) ^ (y >> 3) ^ (x >> 7) ^ (y >> 15)) & 1
        x, y, stride = (x << 1) | a, (y << 1) | b, stride >> 1
    return x, y


def whole_tip(diameter, spacing, count, kept, flow, stride):
    height, width = diameter + 20, int(diameter + count * spacing * diameter + 40)
    canvas = np.where(np.arange(width)[None, :] + .5 < diameter * .9, 0.0, 1.0) * np.ones((height, 1))
    if stride > 1:
        sites = [balanced_site(cx, cy, stride) for cy in range(height // stride + 1) for cx in range(width // stride + 1)]
        xs, ys = np.array([p for p in sites if p[0] < width and p[1] < height]).T
    else:
        ys, xs = np.mgrid[0:height, 0:width]
    color, carried, laid, reads = canvas[ys, xs].copy(), None, [], 0
    for index in range(count):
        inside = (xs + .5 - diameter / 2 - 10 - index * spacing * diameter) ** 2 + (ys + .5 - height / 2) ** 2 < diameter ** 2 / 4
        mean, reads = color[inside].mean(), int(inside.sum())
        load = mean if carried is None else carried
        laid.append(load)
        carried = kept * load + (1 - kept) * mean
        color = np.where(inside, color + (load - color) * flow, color)
    return np.array(laid), reads


def walk():
    s = Svg(WIDTH, 286, 'One color for the whole tip', 'Sampled pixels feed a loop that finds the color of 32 stamps. The colors from 800 samples follow those from all 51,476 pixels.')
    s.rect(0, 0, 252, 286)
    s.head(20, 34, 'Samples')
    pitch, columns, rows, x0, y0 = 26, 8, 8, 22, 56
    s.add(f'<clipPath id="field"><rect x="{x0}" y="{y0}" width="{columns * pitch}" height="{rows * pitch}" rx="10"/></clipPath>')
    for row in range(rows):
        for column in range(columns):
            s.rect(x0 + column * pitch + 1, y0 + row * pitch + 1, pitch - 2, pitch - 2, 'well', 5)
    s.add('<g clip-path="url(#field)">')
    reach, middle = 420, (x0 + 452, y0 + 176)
    s.dot(*middle, reach, 'hot', .16)
    for index in range(4):
        s.path(f'M{middle[0] + index * 4.2 - reach:.1f} {middle[1]}A{reach} {reach} 0 0 1 {middle[0] + index * 4.2:.1f} {middle[1] - reach}', 'hot', width=1.5, opacity=1 - .22 * index)
        s.path(f'M{middle[0] + index * 4.2 - reach:.1f} {middle[1]}A{reach} {reach} 0 0 0 {middle[0] + index * 4.2:.1f} {middle[1] + reach}', 'hot', width=1.5, opacity=1 - .22 * index)
    s.add('</g>')
    for row in range(rows):
        for column in range(columns):
            px, py = balanced_site(column, row, 8)
            dx, dy = x0 + (px + .5) * pitch / 8, y0 + (py + .5) * pitch / 8
            s.dot(dx, dy, 3, 'accent' if math.hypot(dx - middle[0], dy - middle[1]) < reach else 'mid')
    s.rect(270, 0, 270, 286)
    s.head(290, 34, 'Walk', '32 stamps')
    for y, name, tone, ink in ((60, 'mean', 'select', 'ink'), (118, 'load', 'select', 'ink'), (176, 'samples', 'select', 'ink')):
        s.rect(342, y, 104, 36, tone, 11)
        s.text(394, y + 24, name, 15, ink, 600, 'middle')
    s.arrow('M394 100V112')
    s.arrow('M394 158V170')
    s.path('M452 194H468Q484 194 484 178V94Q484 78 468 78H453', 'soft', end='ink')
    s.math(494, 141, '× 32', 15)
    s.path('M336 136H326Q312 136 312 150V222Q312 236 326 236H336', 'hot', end='hot')
    for index in range(8):
        cell(s, 344 + index * 15, 226, 11, 22, 'hot', 4, .3 + .1 * index)
    s.text(394, 270, 'colors', 14, 'soft', 400, 'middle')
    s.rect(558, 0, 322, 286)
    s.head(578, 34, 'Carried color')
    count = 160
    exact, pixels = whole_tip(256, .005, count, .9, .2, 1)
    sampled, sites = whole_tip(256, .005, count, .9, .2, 8)
    assert np.abs(exact - sampled).max() < 1.1 / 255, np.abs(exact - sampled).max() * 255
    print('whole tip', pixels, sites, np.abs(exact - sampled).max() * 255)
    x0, y0, w, h, top = 584, 240, 270, 166, .34
    for group in range(5):
        s.rect(x0 + w * group / 5 + 1, y0 - h, w / 5 - 2, h, 'well', 7)
    sx, sy = x0 + w * (np.arange(count) + .5) / count, lambda v: y0 - h * v / top
    s.path(curve(sx, sy(exact)), 'mid', width=8)
    s.path(curve(sx, sy(sampled)), 'accent', width=2.5)
    s.text(x0, 264, f'{pixels:,} pixels', 14, 'soft', 600)
    s.text(x0 + w, 264, f'{sites} samples', 14, 'accent', 600, 'end')
    s.save('blending-walk.svg')


def absorption(reflectance):
    return .5 * (1 / reflectance + reflectance) - 1


def bands(color):
    return np.maximum(color @ BASIS, 1e-4)


def mixed_bands(a, b, share):
    wa, wb = max(a @ LUMA, 1e-4) * (1 - share) ** 2, max(b @ LUMA, 1e-4) * share ** 2
    k = (absorption(bands(a)) * wa + absorption(bands(b)) * wb) / (wa + wb)
    return 1 / (1 + k + np.sqrt(k * (k + 2)))


def pigment(a, b, share):
    return a if share <= 0 else b if share >= 1 else WEIGHT @ mixed_bands(a, b, share)


def oklab(a, b, share):
    to_lab = lambda c: LAB @ np.cbrt(LMS @ c)
    lab = to_lab(a) * (1 - share) + to_lab(b) * share
    return np.linalg.inv(LMS) @ (np.linalg.inv(LAB) @ lab) ** 3


def colors():
    blue, yellow = (decode(np.array([int(code[i:i + 2], 16) for i in (0, 2, 4)]) / 255) for code in ('002185', 'fcd200'))
    assert np.allclose(WEIGHT @ BASIS.T, np.eye(3), atol=1e-6)
    s = Svg(WIDTH, 262, 'Mixing blue and yellow', 'Reflectance of a blue, a yellow and their mixture in five bands, and the mix of the two in four color spaces. Only the pigment mix turns green.')
    s.rect(0, 0, 400, 262)
    s.head(20, 34, 'Reflectance')
    half = mixed_bands(blue, yellow, .5)
    groups = (('blue', bands(blue), swatch(blue)), ('yellow', bands(yellow), swatch(yellow)), ('half and half', half, swatch(WEIGHT @ half)))
    for index, (name, values, tone) in enumerate(groups):
        left = 20 + index * 124
        for band, value in enumerate(values):
            x = left + band * 22
            s.rect(x, 60, 18, 146, 'well', 5)
            tall = max(146 * float(value), 4)
            s.rect(x, 206 - tall, 18, tall, tone, 5)
        s.text(left + 53, 236, name, 15, 'ink', 600, 'middle')
    s.rect(418, 0, 462, 262)
    s.head(438, 34, 'Mix')
    rows = (('Pigment', pigment), ('Oklab', oklab), ('Encoded', lambda a, b, t: decode(encode(a) * (1 - t) + encode(b) * t)), ('Linear', lambda a, b, t: a * (1 - t) + b * t))
    steps = 13
    for row, (name, mix) in enumerate(rows):
        y = 56 + row * 48
        s.label(438, y + 24, name)
        for index in range(steps):
            s.rect(520 + index * 26.3, y, 23, 38, swatch(mix(blue, yellow, index / (steps - 1))), 6)
    print('pigment half', swatch(pigment(blue, yellow, .5)), 'linear half', swatch((blue + yellow) / 2))
    s.save('blending-colors.svg')


if __name__ == '__main__':
    trace()
    load()
    exchange()
    walk()
    colors()

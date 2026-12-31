import math

import numpy as np

from kit import Svg, paint

WIDTH = 880
OKLAB_TO_SRGB = np.array([[4.0767416621, -3.3077115913, .2309699292], [-1.2684380046, 2.6097574011, -.3413193965], [-.0041960863, -.7034186147, 1.7076147010]])
D65 = (.3127, .3290)
SPACES = {
    'sRGB': (((.64, .33), (.30, .60), (.15, .06)), D65),
    'P3': (((.68, .32), (.265, .69), (.15, .06)), D65),
    'Adobe RGB': (((.64, .33), (.21, .71), (.15, .06)), D65),
}


def axes(s, x, y, w, h, x_name, y_name):
    s.path(f'M{x} {y - h}V{y}H{x + w}', 'mid', width=1.5)
    if x_name:
        s.math(x + w, y + 22, x_name, 15, 'end')
    if y_name:
        s.math(x - 10, y - h + 6, y_name, 15, 'end')


def curve(xs, ys):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in zip(xs, ys))


def encode(v):
    v = np.asarray(v, float)
    return np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 1e-12) ** (1 / 2.4) - .055)


def decode(v):
    v = np.asarray(v, float)
    return np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)


def lightness(y):
    y = np.asarray(y, float)
    return np.where(y > 216 / 24389, 116 * np.cbrt(y) - 16, y * 24389 / 27)


def node(s, x, y, name, value, fill='well', ghost=False):
    s.rect(x, y, 128, 60, 'card' if ghost else fill, 14, 'mid' if ghost else 'none')
    s.text(x + 64, y + 24, name, 15, 'soft' if ghost else 'ink', 600, 'middle')
    s.math(x + 64, y + 47, value, 16, 'middle')


def path():
    s = Svg(WIDTH, 256, 'Encoded and linear', 'Integer tiles and the perceptual composite hold encoded values. Working pages and view math are linear. Float drawings stay linear until the screen.')
    s.rect(0, 0, WIDTH, 120)
    s.rect(0, 136, WIDTH, 120)
    s.label(20, 65, 'Encoded')
    s.label(20, 201, 'Linear')
    columns = [120, 272, 424, 576, 728]
    top, bottom = 30, 166
    node(s, columns[0], top, 'Tile', '*E*(*c*), *a*')
    node(s, columns[2], top, 'Composite', '*E*(*c*)·*a*')
    node(s, columns[4], top, 'Screen', '*E*_{s}(*c*′)')
    node(s, columns[0], bottom, 'Float tile', '*c*, *a*', ghost=True)
    node(s, columns[1], bottom, 'Page', '*c*·*a*', 'select')
    node(s, columns[2], bottom, 'Composite', '*c*·*a*', ghost=True)
    node(s, columns[3], bottom, 'View', '*c* → *c*′', 'select')
    down, up = top + 60, bottom
    s.path(f'M{columns[0] + 108} {down + 5}C{columns[0] + 108} {down + 44} {columns[1] + 52} {up - 44} {columns[1] + 52} {up - 6}', 'soft', end='ink')
    s.path(f'M{columns[1] + 20} {up - 5}C{columns[1] + 20} {up - 44} {columns[0] + 76} {down + 44} {columns[0] + 76} {down + 6}', 'soft', end='ink')
    s.path(f'M{columns[1] + 88} {up - 5}C{columns[1] + 88} {up - 44} {columns[2] + 40} {down + 44} {columns[2] + 40} {down + 6}', 'soft', end='ink')
    s.path(f'M{columns[2] + 88} {down + 5}C{columns[2] + 88} {down + 44} {columns[3] + 40} {up - 44} {columns[3] + 40} {up - 6}', 'soft', end='ink')
    s.path(f'M{columns[3] + 88} {up - 5}C{columns[3] + 88} {up - 44} {columns[4] + 40} {down + 44} {columns[4] + 40} {down + 6}', 'soft', end='ink')
    s.add(f'<path d="M{columns[0] + 134} {bottom + 30}H{columns[1] - 6}" {paint("none", "soft")} stroke-width="2" marker-start="url(#ink)" marker-end="url(#ink)"/>')
    for column in (1, 2):
        s.arrow(f'M{columns[column] + 132} {bottom + 30}H{columns[column + 1] - 5}')
    s.path(f'M{columns[2] + 132} {top + 30}H{columns[4] - 6}', 'accent', end='accent')
    s.text((columns[2] + 128 + columns[4]) / 2, top + 20, 'opaque, 8-bit sRGB', 14, 'soft', 400, 'middle')
    s.save('color-path.svg')


def grid_card(s, left, name, to_axis, from_axis):
    s.rect(left, 0, 280, 270)
    s.head(left + 20, 34, name)
    x0, y0, w, h, code_max, l_max = left + 48, 226, 208, 164, 80, 34
    codes = np.linspace(0, code_max, 400)
    truth = lightness(decode(codes / 255))
    knots = from_axis(np.arange(33) / 32)
    values = lightness(decode(knots))
    guess = np.interp(to_axis(codes / 255), np.arange(33) / 32, values)
    sx = lambda c: x0 + w * np.asarray(c) / code_max
    sy = lambda l: y0 - h * np.asarray(l) / l_max
    axes(s, x0, y0, w, h, 'code', '*L*')
    area = curve(list(sx(codes)) + list(sx(codes))[::-1], list(sy(truth)) + list(sy(guess))[::-1]) + 'Z'
    s.path(area, 'none', 'warm', 0)
    s.path(curve(sx(codes), sy(truth)), 'mid', width=2.5)
    s.path(curve(sx(codes), sy(guess)), 'hot', width=2.5)
    for knot, value in zip(knots * 255, values):
        if knot <= code_max:
            s.dot(float(sx(knot)), float(sy(value)), 5, 'accent')
    s.text(x0, y0 + 22, '0', 14, 'soft', 400, 'middle')
    s.text(float(sx(knots[1] * 255)), y0 + 22, f'{knots[1] * 255:.0f}', 14, 'soft', 400, 'middle')
    return float(np.max(np.abs(truth - guess)))


def cube_point(origin, size, p):
    x, y, z = p
    return origin[0] + size * (x + .42 * y), origin[1] - size * (z + .30 * y)


def tetrahedron_card(s, left):
    s.rect(left, 0, 280, 270)
    s.head(left + 20, 34, 'Four samples')
    origin, size = (left + 54, 216), 118
    at = lambda p: cube_point(origin, size, p)
    corners = [(x, y, z) for x in (0, 1) for y in (0, 1) for z in (0, 1)]
    for a in corners:
        for axis in range(3):
            if a[axis] == 0:
                b = tuple(1 if i == axis else v for i, v in enumerate(a))
                (ax, ay), (bx, by) = at(a), at(b)
                s.path(f'M{ax:.1f} {ay:.1f}L{bx:.1f} {by:.1f}', 'mid', width=1.5)
    route = [(0, 0, 0), (1, 0, 0), (1, 0, 1), (1, 1, 1)]
    t = dict(x=.72, z=.5, y=.28)
    faces = [(0, 1, 2), (0, 2, 3), (1, 2, 3), (0, 1, 3)]
    for face in faces:
        points = [at(route[i]) for i in face]
        s.path(curve(*zip(*points)) + 'Z', 'none', 'accent', 0, opacity=.14)
    for a, b in ((0, 1), (1, 2), (2, 3)):
        (ax, ay), (bx, by) = at(route[a]), at(route[b])
        s.path(f'M{ax:.1f} {ay:.1f}L{bx:.1f} {by:.1f}', 'accent', width=2.5)
    for p in corners:
        x, y = at(p)
        s.dot(x, y, 6 if p in route else 4, 'accent' if p in route else 'mid')
    x, y = at((t['x'], t['y'], t['z']))
    s.dot(x, y, 6.5, 'hot')
    for index, (dx, dy) in enumerate(((-4, 24), (6, 24), (16, 5), (14, -8))):
        px, py = at(route[index])
        s.math(px + dx, py + dy, f'*p*_{{{index}}}', 16, 'middle' if index < 2 else 'start')


def profile():
    s = Svg(WIDTH, 270, 'Sampling a profile', 'With 33 grid points spaced evenly in linear light, the darkest 49 codes share one cell and interpolate too light or dark. Spaced by the sRGB curve, the points follow the response. A lookup blends the four corners of one tetrahedron.')
    print('linear grid error', grid_card(s, 0, 'Linear steps', decode, encode))
    print('encoded grid error', grid_card(s, 300, 'sRGB steps', lambda v: v, lambda v: v))
    tetrahedron_card(s, 600)
    s.save('color-profile.svg')


def smooth_blob(points):
    points = np.asarray(points, float)
    n = len(points)
    parts = [f'M{points[0][0]:.1f} {points[0][1]:.1f}']
    for i in range(n):
        p0, p1, p2, p3 = (points[(i + k) % n] for k in (-1, 0, 1, 2))
        a, b = p1 + (p2 - p0) / 6, p2 - (p3 - p1) / 6
        parts.append(f'C{a[0]:.1f} {a[1]:.1f} {b[0]:.1f} {b[1]:.1f} {p2[0]:.1f} {p2[1]:.1f}')
    return ''.join(parts) + 'Z'


def shorten(a, b, start, end):
    a, b = np.asarray(a, float), np.asarray(b, float)
    unit = (b - a) / np.linalg.norm(b - a)
    a, b = a + unit * start, b - unit * end
    return f'M{a[0]:.1f} {a[1]:.1f}L{b[0]:.1f} {b[1]:.1f}'


def proof():
    s = Svg(WIDTH, 270, 'Proof table', 'A color outside the ink gamut moves on its first trip through the profile and barely on the second. The table stores both distances at grid points spaced by the square of the index. Between two points, interpolating the distances finds the real edge, and interpolating their score does not.')
    s.rect(0, 0, 280, 270)
    s.head(20, 34, 'Two trips')
    s.path(smooth_blob([(44, 150), (74, 92), (134, 84), (172, 130), (166, 196), (112, 234), (62, 210)]), 'mid', 'well', 1.5)
    s.text(98, 168, 'ink', 15, 'soft', 600, 'middle')
    original, once, twice = (242, 88), (176, 142), (146, 158)
    s.path(shorten(original, once, 9, 9), 'hot', width=2.5, end='hot')
    s.path(shorten(once, twice, 7, 7), 'soft', width=2, end='ink')
    s.dot(*original, 7, 'hot')
    s.dot(*once, 5.5, 'ink')
    s.dot(*twice, 5.5, 'ink')
    s.math(218, 134, '*d*_{1}', 17)
    s.math(150, 188, '*d*_{2}', 17)
    s.rect(300, 0, 280, 270)
    s.head(320, 34, 'Dark grid')
    side, x0, y0, shown = 192, 344, 246, 16
    ticks = [(i / shown) ** 2 * side for i in range(shown + 1)]
    for tick in ticks:
        s.path(f'M{x0 + tick:.1f} {y0}V{y0 - side}', 'pale', width=1.25)
        s.path(f'M{x0} {y0 - tick:.1f}H{x0 + side}', 'pale', width=1.25)
    for a in ticks:
        for b in ticks:
            s.dot(x0 + a, y0 - b, 2.2, 'accent')
    s.math(330, y0 - side + 14, '*t*²', 16, 'end')
    s.rect(600, 0, 280, 270)
    s.head(620, 34, 'Between points')
    x0, y0, w, h, top = 640, 234, 216, 172, 11.5
    axes(s, x0, y0, w, h, '', '')
    t = np.linspace(0, 1, 400)
    first, second = 9 + 3 * t, 4 + 5 * t
    score = np.where(second < 5, first, first / second)
    blended = score[0] + (score[-1] - score[0]) * t
    sx, sy = x0 + w * t, lambda v: y0 - h * np.asarray(v) / top
    s.path(f'M{x0} {float(sy(5)):.1f}H{x0 + w}', 'mid', width=1.5, dash='3 6')
    s.text(x0 - 8, float(sy(5)) + 5, '5', 14, 'soft', 400, 'end')
    split = int(np.argmax(second >= 5))
    s.path(curve(sx, sy(blended)), 'mid', width=2.5)
    s.path(curve(sx[:split], sy(score[:split])), 'accent', width=3)
    s.path(curve(sx[split:], sy(score[split:])), 'accent', width=3)
    s.path(f'M{sx[split]:.1f} {float(sy(score[split - 1])) + 6:.1f}V{float(sy(score[split])) - 6:.1f}', 'accent', width=1.5, dash='2 5')
    for end in (0, -1):
        s.dot(float(sx[end]), float(sy(score[end])), 5.5, 'accent')
    s.math(x0 + 54, float(sy(9.5)), '*d*_{1}, *d*_{2} stored', 15)
    s.text(x0 + 116, float(sy(5.9)), 'score stored', 15, 'soft')
    s.save('color-proof.svg')


PQ = dict(m1=2610 / 16384, m2=2523 / 32, c1=3424 / 4096, c2=2413 / 128, c3=2392 / 128)
GRAY, COMPRESSION, HEADROOM, PIVOT = -2.473931, .6, 2.3004484, -2.187627


def pq_encode(nits):
    p = np.power(np.maximum(np.asarray(nits, float), 0) / 10000, PQ['m1'])
    return np.power((PQ['c1'] + PQ['c2'] * p) / (1 + PQ['c3'] * p), PQ['m2'])


def pq_decode(code):
    p = np.power(np.asarray(code, float), 1 / PQ['m2'])
    return 10000 * np.power(np.maximum(p - PQ['c1'], 0) / (PQ['c2'] - PQ['c3'] * p), 1 / PQ['m1'])


def bt2390(x, headroom):
    x = np.asarray(x, float)
    if headroom == 0:
        return np.minimum(x, 1)
    peak = 2 ** headroom
    pq_peak = pq_encode(peak * 203)
    output = pq_encode(203) / pq_peak
    knee = max(2 * output - 1, 0)
    q = pq_encode(x * 203) / pq_peak
    t = np.clip((q - knee) / (1 - knee), 0, 1)
    bent = (2 * t**3 - 3 * t**2 + 1) * knee + (t**3 - 2 * t**2 + t) * (1 - knee) + (-2 * t**3 + 3 * t**2) * output
    mapped = np.clip(pq_decode(bent * pq_peak) / 203, 0, 1)
    return np.where(x >= peak, 1, np.where(q <= knee, x, mapped))


def log_odds(y):
    return np.log2(y / (1 - y))


def rendition(log_y, base):
    headroom = max(HEADROOM * (1 - COMPRESSION) + COMPRESSION * GRAY, 0)
    broad = GRAY + (1 - COMPRESSION) * (base - GRAY)
    macro, micro = 1.3 * 2 ** -.15, 1.3 * 2 ** .15
    limit = 2.0 ** -24
    u = log_odds(np.clip(bt2390(2 ** (broad + log_y - base), headroom), limit, 1 - limit))
    b = log_odds(np.clip(bt2390(2 ** broad, headroom), limit, 1 - limit))
    odds = 2 ** (PIVOT + macro * (b - PIVOT) + micro * (u - b))
    return odds / (1 + odds)


def reduce_line(line):
    n = len(line)
    kernel = np.array([1, 4, 6, 4, 1]) / 16
    centers = np.arange((n + 1) // 2) * 2
    return sum(k * line[np.clip(centers + o, 0, n - 1)] for k, o in zip(kernel, range(-2, 3)))


def expand_line(line, n):
    return np.interp(np.arange(n) * .5, np.arange(len(line)), line)


def pyramid(line):
    levels = [line]
    while len(levels[-1]) > 1:
        levels.append(reduce_line(levels[-1]))
    return levels


def illumination(line, sigma=1.5):
    original = pyramid(line)
    low, high = line.min(), line.max()
    intervals = max(math.ceil((high - low) / .5), 1)
    step = (high - low) / intervals
    detail = [np.zeros_like(level) for level in original]
    for index in range(intervals + 1):
        d = (line - (low + index * step)) / sigma
        remapped = pyramid(sigma * d / (1 + np.abs(d)))
        for level in range(len(original) - 1):
            q = np.clip((original[level] - low) / step, 0, intervals)
            weight = np.maximum(1 - np.abs(q - index), 0)
            detail[level] += weight * (remapped[level] - expand_line(remapped[level + 1], len(remapped[level])))
    for level in reversed(range(len(original) - 1)):
        detail[level] += expand_line(detail[level + 1], len(detail[level]))
    return line - detail[0]


def tone():
    s = Svg(WIDTH, 270, 'Fitting brightness', 'On an HDR screen values follow a straight line and bend from three quarters of the headroom. For an SDR screen the local base keeps the bright and dark sides apart, so the texture on each side survives.')
    s.rect(0, 0, 280, 270)
    s.head(20, 34, 'HDR screen')
    x0, y0, w, h, x_max, y_max = 48, 226, 208, 164, 8, 4.6
    axes(s, x0, y0, w, h, '*p*', '')
    x = np.linspace(0, x_max, 600)
    sx, sy = lambda v: x0 + w * np.asarray(v) / x_max, lambda v: y0 - h * np.asarray(v) / y_max
    for headroom, tone_name in ((2, 'mid'), (4, 'hot')):
        knee = .75 * headroom
        y = np.where(x <= knee, x, headroom - (headroom - knee) ** 2 / (x + headroom - 2 * knee))
        s.path(f'M{x0} {float(sy(headroom)):.1f}H{x0 + w}', 'mid', width=1.5, dash='3 6')
        s.path(curve(sx(x), sy(y)), tone_name, width=2.5)
        s.dot(float(sx(knee)), float(sy(knee)), 4.5, tone_name)
        s.math(x0 - 10, float(sy(headroom)) + 5, f'{headroom}', 15, 'end')
    s.rect(300, 0, 580, 270)
    s.head(320, 34, 'SDR rendition')
    count = 512
    p = np.arange(count) / count
    broad = np.where(p < .5, -6.6, .3)
    texture = .5 * np.sin(p * 2 * math.pi * 11) + .25 * np.sin(p * 2 * math.pi * 29 + 1)
    line = broad + texture
    base = illumination(line)
    x0, w, low, high = 348, 230, -8.2, 2.4
    axes(s, x0, y0, w, h, '', '')
    sx, sy = x0 + w * p, lambda v: y0 - h * (np.asarray(v) - low) / (high - low)
    s.path(curve(sx, sy(line)), 'mid', width=2)
    s.path(curve(sx, sy(base)), 'accent', width=3)
    s.math(x0 + 12, y0 - h + 12, 'log_{2} *Y*', 15)
    s.math(x0 + 86, y0 - 66, '*B*', 17)
    s.arrow('M586 144H604')
    x0, w = 624, 230
    axes(s, x0, y0, w, h, '', '')
    sx, sy = x0 + w * p, lambda v: y0 - h * encode(v) / 1.12
    s.path(curve(sx, sy(rendition(line, line))), 'mid', width=2)
    s.path(curve(sx, sy(rendition(line, base))), 'hot', width=2.5)
    s.math(x0 + 12, y0 - h + 12, '*E*(*Y*′)', 15)
    s.text(x0 + w * .75, float(sy(rendition(line, line)[count // 2:].min())) + 24, 'global', 15, 'soft', 400, 'middle')
    s.text(x0 + w * .75, y0 - h + 2, 'local', 15, 'ink', 600, 'middle')
    s.save('color-tone.svg')


def xyz_matrix(primaries, white):
    columns = np.array([[x / y, 1, (1 - x - y) / y] for x, y in primaries]).T
    return columns * np.linalg.solve(columns, white_xyz(white))


def white_xyz(white):
    return np.array([white[0] / white[1], 1, (1 - white[0] - white[1]) / white[1]])


def from_srgb(space):
    return np.linalg.solve(xyz_matrix(*SPACES[space]), xyz_matrix(*SPACES['sRGB']))


def slopes(a, b):
    return np.array([.3963377774 * a + .2158037573 * b, -.1055613458 * a - .0638541728 * b, -.0894841775 * a - 1.2914855480 * b])


def channels(matrix, a, b, saturation):
    return matrix @ (1 + slopes(a, b)[:, None] * np.atleast_1d(saturation)) ** 3


def boundary_roots(matrix, a, b):
    k = slopes(a, b)
    found = []
    for row in matrix:
        for root in np.roots([row @ k**3, 3 * row @ k**2, 3 * row @ k, row.sum()]):
            if abs(root.imag) < 1e-9 and root.real > 0:
                found.append(root.real)
    return sorted(found)


def max_saturation(matrix, a, b):
    return max(r for r in boundary_roots(matrix, a, b) if (channels(matrix, a, b, r) >= -1e-9).all())


def toe_inverse(x):
    return (x * x + .206 * x) / ((1.206 / 1.03) * (x + .03))


def okhsv_lc(matrix, hue, s, v):
    a, b = math.cos(math.radians(hue)), math.sin(math.radians(hue))
    s_max = max_saturation(matrix, a, b)
    cusp_l = np.cbrt(1 / channels(matrix, a, b, s_max).max())
    t_max = cusp_l * s_max / (1 - cusp_l)
    k = 1 - .5 / s_max
    divisor = .5 + t_max - t_max * k * s
    lv, cv = 1 - s * .5 / divisor, s * t_max * .5 / divisor
    scale = np.cbrt(1 / channels(matrix, a, b, cv / lv).max(axis=0)) / toe_inverse(lv)
    light = toe_inverse(v * lv) * scale
    return light, light * cv / lv


def gamut():
    s = Svg(WIDTH, 270, 'Finding the gamut edge', 'Near blue the red channel dips below zero and comes back before green ends the gamut, so the outermost valid root is the edge. The same search gives the outline of each RGB space. Saturation and value then fill the slice at one hue.')
    matrix = OKLAB_TO_SRGB
    s.rect(0, 0, 280, 270)
    s.head(20, 34, 'Hue 264.1°')
    x0, zero, w, low, high = 30, 172, 226, .55, .72
    hue = math.radians(264.1)
    a, b = math.cos(hue), math.sin(hue)
    x = np.linspace(low, high, 400)
    red, green, _ = channels(matrix, a, b, x)
    unit = 3600
    sx = lambda v: x0 + w * (np.asarray(v) - low) / (high - low)
    sy = lambda v: zero - unit * np.asarray(v)
    s.path(f'M{x0} {zero}H{x0 + w}', 'mid', width=1.5)
    for values, name, tone_name in ((red, '*R*', 'hot'), (green, '*G*', 'mid')):
        inside = (sy(values) > 62) & (sy(values) < 206)
        s.path(curve(sx(x[inside]), sy(values[inside])), tone_name, width=2.5)
    s.math(float(sx(.5795)) - 14, 84, '*R*', 17, 'end')
    s.math(float(sx(.6845)) + 14, 84, '*G*', 17)
    leave, reenter, edge = [r for r in boundary_roots(matrix, a, b) if low < r < high]
    bar = 226
    for start, end, fill in ((low, leave, 'accent'), (reenter, edge, 'accent')):
        s.rect(float(sx(start)), bar - 6, float(sx(end) - sx(start)), 12, fill, 6)
    s.rect(float(sx(leave)) + 4, bar - 6, float(sx(reenter) - sx(leave)) - 8, 12, 'pale', 6)
    for root in (leave, reenter):
        s.dot(float(sx(root)), zero, 5, 'mid')
    s.dot(float(sx(edge)), zero, 6.5, 'accent')
    s.math(x0 + w, bar + 30, '*C*/*L*', 15, 'end')
    s.rect(300, 0, 280, 270)
    s.head(320, 34, 'Three spaces')
    cx, cy, scale = 440, 120, 188
    s.path(f'M{cx - 96} {cy}H{cx + 104}M{cx} {cy - 62}V{cy + 132}', 'pale', width=1.5)
    ray = math.radians(264.1)
    s.path(f'M{cx} {cy}L{cx + scale * .69 * math.cos(ray):.1f} {cy - scale * .69 * math.sin(ray):.1f}', 'mid', width=1.75, dash='3 6')
    outlines = {}
    for name in ('sRGB', 'P3', 'Adobe RGB'):
        transform = from_srgb(name) @ OKLAB_TO_SRGB
        points = []
        for degrees in np.arange(0, 360, .5):
            a, b = math.cos(math.radians(degrees)), math.sin(math.radians(degrees))
            r = max_saturation(transform, a, b)
            points.append((cx + scale * r * a, cy - scale * r * b))
        outlines[name] = points
        print(name, 'reach', np.min(points, axis=0), np.max(points, axis=0))
    for name, tone_name, width in (('Adobe RGB', 'mid', 2), ('P3', 'hot', 2), ('sRGB', 'accent', 2.75)):
        s.path(curve(*zip(*outlines[name])) + 'Z', tone_name, width=width)
    s.text(332, 156, 'Adobe', 14)
    s.text(cx + 80, 206, 'P3', 14)
    s.text(cx + 12, cy + 60, 'sRGB', 14)
    s.math(cx + 106, cy - 8, '*a*', 15, 'end')
    s.math(cx + 8, cy - 54, '*b*', 15)
    s.rect(600, 0, 280, 270)
    s.head(620, 34, 'One hue')
    hue, x0, y0, w, h, c_max = 30, 640, 232, 214, 170, .28
    axes(s, x0, y0, w, h, '', '*L*')
    s.math(x0 + w + 2, y0 + 22, '*C*', 15, 'end')
    sx, sy = lambda c: x0 + w * np.asarray(c) / c_max, lambda l: y0 - h * np.asarray(l)
    fine = np.linspace(0, 1, 120)
    for v in np.linspace(.2, 1, 5):
        light, chroma = okhsv_lc(matrix, hue, np.maximum(fine, 1e-6), v)
        s.path(curve(sx(chroma), sy(light)), 'accent' if v == 1 else 'pale', width=2.75 if v == 1 else 1.75)
    for sat in np.linspace(0, 1, 6)[1:]:
        light, chroma = okhsv_lc(matrix, hue, np.array([sat]), np.maximum(fine, 1e-6)[:, None])
        s.path(curve(sx(chroma[:, 0]), sy(light[:, 0])), 'accent' if sat == 1 else 'pale', width=2.75 if sat == 1 else 1.75)
    light, chroma = okhsv_lc(matrix, hue, np.array([1.]), 1.)
    s.dot(float(sx(chroma[0])), float(sy(light[0])), 6, 'hot')
    s.save('color-gamut.svg')


for draw in (path, profile, proof, tone, gamut):
    draw()

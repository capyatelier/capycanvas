import math
import numpy as np
from kit import Svg, paint

ACROSS = 880


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def ribbon(s, points, widths, fill, opacity=1):
    points = np.asarray(points, float)
    tangents = np.gradient(points, axis=0)
    normals = np.stack([-tangents[:, 1], tangents[:, 0]], 1) / np.hypot(*tangents.T)[:, None]
    half = np.asarray(widths)[:, None] / 2
    left, right = points + normals * half, points - normals * half
    extra = f' fill-opacity="{opacity}"' if opacity != 1 else ''
    s.add(f'<path d="{polyline(left)}L{polyline(right[::-1])[1:]}Z" {paint(fill)}{extra}/>')


def ring(s, x, y, r, stroke, fill='card', width=2):
    s.add(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r}" {paint(fill, stroke)} stroke-width="{width}"/>')


def bracket(s, x0, x1, y, tone='soft', drop=6):
    s.path(f'M{x0:.1f} {y - drop}V{y}H{x1:.1f}V{y - drop}', tone, width=2)


def tail():
    row_height, gap = 160, 20
    s = Svg(ACROSS, 2 * row_height + gap, 'Committed contacts and the replaceable tail',
            'Two frames of one stroke. The committed part ends 8 ms before the newest sample. A copy of the brush state runs through the newer samples and the forecast. In the next frame the committed part has grown and the tail is drawn again.')
    left, scale = 140, 15.6
    path = lambda ms: 21 * math.sin(ms / 9.2 + 2.3) + 5 * math.sin(ms / 3.6)
    period, lag, forecast = 4.17, 8, 8
    grid = np.linspace(0, 1, 60)
    ease = grid ** 2 * (3 - 2 * grid)
    frames = (('Frame', 7, -13), ('Next frame', 9, 9))
    for index, (name, newest, drift) in enumerate(frames):
        top = index * (row_height + gap)
        middle = top + 82
        s.rect(0, top, ACROSS, row_height)
        s.label(20, middle + 5, name)
        now = newest * period
        frontier = max(step * period for step in range(newest + 1) if step * period <= now - lag)
        place = lambda ms, since=now, bend=drift: (left + scale * ms, middle + path(ms) + (bend * ((ms - since) / forecast) ** 2 if ms > since else 0))
        span = lambda a, b, **more: [place(ms, **more) for ms in np.linspace(a, b, 60)]
        start, live, end = (place(ms)[0] for ms in (frontier, now, now + forecast))
        s.path(f'M{start:.1f} {top + 24}V{top + 118}', 'mid', width=1.5, dash='2 5')
        ribbon(s, span(0, frontier), np.minimum(16, 5 + 40 * grid), 'ink')
        ribbon(s, span(now, now + forecast), 16 * (1 - .25 * ease), 'select')
        ribbon(s, span(frontier, now), np.full(60, 16), 'accent')
        if index:
            before = frames[0][1] * period
            s.path(polyline(span(before, before + forecast, since=before, bend=frames[0][2])), 'hot', width=2, dash='1 6')
        for step in range(1, newest + 1):
            s.dot(*place(step * period), 3.4, 'on' if step * period > frontier else 'card')
        base = top + row_height - 36
        bracket(s, place(0)[0], start - 3, base)
        bracket(s, start + 3, live - 3, base, 'accent')
        bracket(s, live + 3, end, base, 'accent')
        s.text((place(0)[0] + start) / 2, base + 21, 'committed', 14, 'soft', anchor='middle')
        s.text((start + live) / 2, base + 21, '8 ms', 14, 'ink', 600, 'middle')
        s.text((live + end) / 2, base + 21, 'forecast', 14, 'soft', anchor='middle')
        s.rect(start - 78, top + 12, 60, 26, 'ink', 9)
        s.text(start - 48, top + 30, 'state', 14, 'card', 600, 'middle')
        s.rect(start + 18, top + 12, 60, 26, 'accent', 9)
        s.text(start + 48, top + 30, 'copy', 14, 'on', 600, 'middle')
        s.arrow(f'M{start - 14:.1f} {top + 25}H{start + 14:.1f}')
    s.save('stroke-input-tail.svg')


def kernel(u):
    return np.where((u >= 0) & (u <= 1), 20 * u * (1 - u) ** 3, 0)


def kernel_mass(u):
    u = min(max(u, 0), 1)
    return u * u * (10 + u * (-20 + u * (15 - 4 * u)))


def kernel_moment(u):
    u = min(max(u, 0), 1)
    return u ** 3 * (20 / 3 + u * (-15 + u * (12 - 10 / 3 * u)))


def noise_gain(support):
    gain = 0
    for j in range(math.ceil(support) + 1):
        lo, mid, hi = ((min(max((j + step) / support, 0), 1)) for step in (-1, 0, 1))
        weight = ((1 - j) * (kernel_mass(mid) - kernel_mass(lo)) + support * (kernel_moment(mid) - kernel_moment(lo))
                  + (1 + j) * (kernel_mass(hi) - kernel_mass(mid)) - support * (kernel_moment(hi) - kernel_moment(mid)))
        gain += weight * weight
    return gain


def calibrated_support(tau, interval):
    target = math.tanh(interval / (2 * tau))
    lo, hi = 0, max(200 / 63 * tau / interval, 1)
    for _ in range(28):
        middle = (lo + hi) / 2
        lo, hi = (middle, hi) if noise_gain(middle) > target else (lo, middle)
    return interval * (lo + hi) / 2


def smoothed(times, samples, support, at):
    ages = (np.arange(1200) + .5) / 1200
    weights = kernel(ages) / 1200
    source = at - ages * support
    return np.array([np.sum(weights * np.interp(source, times, samples[:, axis])) for axis in range(2)])


def smoothing():
    s = Svg(ACROSS, 300, 'Smoothing as a convolution',
            'Left, jittered samples and the smoothed curve through them; the curve ends behind the newest sample and a dashed continuation reaches it. Right, the kernel over the last unit of the adaptive clock, which crosses two blocks of stored moments.')
    s.rect(0, 0, 520, 300)
    s.rect(544, 0, 336, 300)
    random = np.random.default_rng(12)
    interval, count = 1 / 240, 100
    times = np.arange(count) * interval
    span = times[-1]
    along = times / span
    clean = np.stack([40 + 436 * along, 164 + 92 * np.sin(along * 8.4 + .5) * (1 - .2 * along)], 1)
    samples = clean + random.normal(0, 4.6, clean.shape) * [.6, 1]
    support = calibrated_support(.2 * .2, interval)
    curve = [smoothed(times, samples, support, at) for at in np.linspace(0, span, 240)]
    finish = [smoothed(times, samples, support, at) for at in np.linspace(span, span + support, 60)]
    s.head(20, 34, 'Path')
    s.path(polyline(samples), 'mid', width=1.5)
    for x, y in samples:
        s.dot(x, y, 2.2, 'mid')
    s.path(polyline(curve), 'accent', width=4.5)
    s.path(polyline(finish), 'accent', width=3, dash='1 7')
    s.dot(*samples[-1], 6, 'hot')
    s.dot(*curve[-1], 6, 'accent')

    s.head(564, 34, 'Kernel')
    s.math(860, 34, '*h*(*u*) = 20*u*(1 − *u*)³', 16, 'end')
    unit, origin, base, peak = 176, 564, 190, 108
    clock = 1.62
    at = lambda z: origin + z * unit - 24
    s.path(f'M{origin} {base}H860', 'mid', width=2)
    ages = np.linspace(0, 1, 120)
    height = lambda u: base - peak * kernel(u) / kernel(.25)
    outline = [(at(clock - u), height(u)) for u in ages]
    s.add(f'<path d="{polyline(outline)}Z" {paint("select")}/>')
    s.path(polyline(outline), 'accent', width=3)
    s.math(at(clock) + 2, base + 22, '*z*', 16, 'middle')
    s.math(at(clock - 1), base + 22, '*z* − 1', 16, 'middle')
    for block, (begin, end) in enumerate(((.14, 1), (1, 1.82))):
        x0, x1 = at(begin) + (3 if block else 0), at(end) - (0 if block else 3)
        s.rect(x0, 228, x1 - x0, 30, 'well', 9)
        used = (max(begin, clock - 1), min(end, clock))
        u0, u1 = at(used[0]) + (3 if block else 0), at(used[1]) - (0 if block else 3)
        s.rect(u0, 228, u1 - u0, 30, 'accent', 9)
    s.text((at(clock - 1) + at(1)) / 2, 248, 'block', 14, 'on', 600, 'middle')
    s.text((at(1) + at(clock)) / 2, 248, 'block', 14, 'on', 600, 'middle')
    power = lambda value: f'<tspan dy="-5" font-size="11">{value}</tspan><tspan dy="5">\u200b</tspan>'
    s.math(712, 283, f'∫ *q z*{power("j")} d*z*,  *j* = 0…4', 15, 'middle')
    s.save('stroke-input-smoothing.svg')


def trajectory(p, t):
    if p[4] < 0:
        t = min(t, max(-p[2] / p[4], 0))
    steps = np.linspace(0, t, 41)
    speed = p[2] + p[4] * steps
    heading = p[3] + p[5] * steps
    return np.array([p[0] + np.trapezoid(speed * np.cos(heading), steps), p[1] + np.trapezoid(speed * np.sin(heading), steps)])


def jacobian(p, t):
    step = 1e-4
    return np.stack([(trajectory(p + step * unit, t) - trajectory(p - step * unit, t)) / (2 * step) for unit in np.eye(6)], 1)


def fit(times, samples, start):
    span = times[-1] - times[0]
    scaled = (times - times[0]) / span
    weights = np.exp(-(times[-1] - times) / 48)
    p = np.array(start, float) * [1, 1, span, 1, span * span, span]
    damping = 1e-3
    cost = lambda q: sum(w * np.sum((sample - trajectory(q, t)) ** 2) for w, t, sample in zip(weights, scaled, samples))
    current = cost(p)
    for _ in range(12):
        rows = [jacobian(p, t) for t in scaled]
        normal = sum(w * j.T @ j for w, j in zip(weights, rows))
        right = sum(w * j.T @ (sample - trajectory(p, t)) for w, j, t, sample in zip(weights, rows, scaled, samples))
        change = np.linalg.solve(normal + damping * (np.diag(np.diag(normal)) + np.eye(6)), right)
        trial = cost(p + change)
        if trial < current:
            p, current, damping = p + change, trial, damping * .25
        else:
            damping *= 10
    rows = [jacobian(p, t) for t in scaled]
    inverse = np.linalg.inv(sum(w * j.T @ j for w, j in zip(weights, rows)))
    influence = [inverse @ (w * j.T) for w, j in zip(weights, rows)]
    return p, span, sum(k @ k.T for k in influence)


def prediction():
    s = Svg(ACROSS, 300, 'A forecast and its error budget',
            'Left, a motion model fitted over nested windows of the newest samples. The 128 ms fit misses the samples after a change of direction, the 64 ms fit explains them and is continued ahead of the pen with growing uncertainty. Right, the standard deviation of the forecast position against time ahead, cut where it crosses the budget.')
    s.rect(0, 0, 560, 300)
    s.rect(584, 0, 296, 300)
    random = np.random.default_rng(7)
    noise = .42
    interval = 1000 / 240
    times = np.arange(-30, 1) * interval
    bend = -66
    opening = np.array([0, 0, 1.3, -.34, -.002, -.0042])
    turned = trajectory(opening, bend - times[0])
    closing = np.array([*turned, 1.17, -.34 - .0042 * (bend - times[0]), .003, .0165])
    truth = np.array([trajectory(opening, t - times[0]) if t < bend else trajectory(closing, t - bend) for t in times])
    samples = truth + random.normal(0, noise, truth.shape)
    recent = times >= -64
    p, span, shape = fit(times[recent], samples[recent], closing)
    whole = fit(times, samples, np.array([0, 0, 1.2, -1, 0, .008]))[0]
    covariance = shape * noise ** 2
    ahead = np.arange(0, 66, 2)
    centers = [trajectory(p, 1 + ms / span) for ms in ahead]
    rows = [jacobian(p, 1 + ms / span) for ms in ahead]
    spread = [math.sqrt(np.trace(row @ covariance @ row.T)) for row in rows]
    budget = math.sqrt(4 + 9.21 * noise ** 2)
    allowed = max(ms for ms, sigma in zip(ahead, spread) if sigma <= budget)

    s.head(20, 34, 'Fit')
    zoom = 2.35
    origin = np.array([38, 172])
    place = lambda point: tuple(origin + zoom * np.asarray(point))
    visible = [(center, sigma) for center, sigma, ms in zip(centers, spread, ahead) if ms <= allowed]
    for center, sigma in visible[::-1]:
        s.dot(*place(center), max(5, 2 * zoom * sigma), 'select')
    s.path(polyline([place(trajectory(whole, t)) for t in np.linspace(0, 1, 80)]), 'mid', width=2)
    s.path(polyline([place(trajectory(p, t)) for t in np.linspace(0, 1, 60)]), 'accent', width=3)
    s.path(polyline([place(center) for center, _ in visible]), 'accent', width=3, dash='1 7')
    for sample in samples:
        s.dot(*place(sample), 3.2, 'soft')
    s.dot(*place(samples[-1]), 6, 'hot')
    newest = place(samples[-1])[0]
    for row, window in enumerate((128, 64, 32)):
        first = next(index for index, t in enumerate(times) if t >= -window)
        x0, y = place(samples[first])[0], 228 + row * 24
        chosen = window == 64
        s.path(f'M{x0:.1f} {y}H{newest:.1f}', 'accent' if chosen else 'mid', width=6)
        s.text(newest + 14, y + 5, f'{window} ms', 14, 'ink' if chosen else 'soft', 600 if chosen else 400)

    s.head(604, 34, 'Error')
    left, right, bottom, top = 632, 856, 250, 60
    limit = budget * 1.7
    at = lambda ms, sigma: (left + (right - left) * ms / 64, bottom - (bottom - top) * sigma / limit)
    s.path(f'M{left} {top}V{bottom}H{right}', 'mid', width=2)
    curve = [at(ms, sigma) for ms, sigma in zip(ahead, spread) if sigma <= limit]
    s.path(polyline(curve), 'mid', width=3)
    s.path(polyline(curve[:len(visible)]), 'accent', width=4)
    s.path(f'M{left} {at(0, budget)[1]:.1f}H{right}', 'hot', width=2, dash='2 6')
    s.text(left + 10, at(0, budget)[1] - 10, 'budget', 14, 'ink', 600)
    x, y = at(allowed, spread[len(visible) - 1])
    s.path(f'M{x:.1f} {y:.1f}V{bottom}', 'accent', width=2, dash='2 6')
    s.dot(x, y, 6, 'accent')
    s.text(left, 274, '0', 14, 'soft', anchor='middle')
    s.text(right, 274, '64 ms', 14, 'soft', anchor='end')
    s.math(604, (top + bottom) / 2 + 5, '*σ*', 17)
    s.save('stroke-input-prediction.svg')
    return allowed, spread[-1], budget


def frames():
    s = Svg(ACROSS, 300, 'When a frame starts',
            'Three schedules against the same pen samples and display refreshes. Paced frames start just before the refresh by a learned lead. On iPad a frame starts at each display update. Into the scanned-out buffer a frame starts when input arrives.')
    s.rect(0, 0, ACROSS, 300)
    left, scale, period = 168, 27.2, 1000 / 120
    at = lambda ms: left + scale * ms
    refreshes = [period * step for step in range(1, 4)]
    samples = [period / 2 * step + .7 for step in range(6)]
    s.label(20, 42, 'Samples')
    for ms in samples:
        s.dot(at(ms), 37, 5, 'mid')
    for ms in refreshes:
        s.path(f'M{at(ms):.1f} 62V280', 'mid', width=1.5, dash='2 6')
    work, margin = 2.5, 1.1
    rows = {
        'Paced': [(ms - work - margin, ms) for ms in refreshes],
        'Display update': [(ms - period + .45, ms) for ms in refreshes],
        'On arrival': [(ms + .15, None) for ms in samples],
    }
    for row, (name, starts) in enumerate(rows.items()):
        y = 80 + row * 70
        s.label(20, y + 22, name)
        for start, shown in starts:
            length = work if name != 'On arrival' else 1.7
            s.rect(at(start), y, scale * length, 34, 'accent', 9)
            end = at(start + length)
            if shown is not None:
                s.path(f'M{end + 5:.1f} {y + 17}H{at(shown) - 9:.1f}', 'hot', width=2, dash='1 5')
                s.dot(at(shown), y + 17, 6, 'hot')
            else:
                s.dot(end + 9, y + 17, 6, 'hot')
    first = rows['Paced'][0]
    bracket(s, at(first[0]), at(first[1]), 130)
    s.text((at(first[0]) + at(first[1])) / 2, 148, 'lead', 14, 'ink', 600, 'middle')
    s.save('stroke-input-frames.svg')


def outline(progress, exponent):
    return (1 - (1 - progress) ** 2) ** exponent


def spacing():
    s = Svg(ACROSS, 300, 'Spacing and tapers',
            'Left, contacts placed at equal distances along the path; the distance left over at one sample carries into the next segment. Right, a tapered line whose end stays held until the pen can no longer change it, and three taper profiles.')
    s.rect(0, 0, 428, 300)
    s.rect(452, 0, 428, 300)
    s.head(20, 34, 'Spacing')
    corners = np.array([(44, 236), (124, 92), (190, 148), (300, 112), (384, 236)], float)
    step, distance_until_next, contacts, carried = 38, 0, [], []
    for a, b in zip(corners, corners[1:]):
        distance = math.dist(a, b)
        traveled = distance_until_next
        last = None
        while traveled <= distance:
            last = a + (b - a) * traveled / distance
            contacts.append(last)
            traveled += step
        distance_until_next = traveled - distance
        carried.append((last, b, distance_until_next))
    s.path(polyline(corners), 'mid', width=2)
    for x, y in contacts:
        ring(s, x, y, 15, 'accent', 'select', 2)
    for index, (last, corner, remainder) in enumerate(carried[:-1]):
        following = corners[index + 2] - corners[index + 1]
        target = corner + following / np.hypot(*following) * remainder
        s.path(polyline([last, corner, target]), 'hot', width=3.5)
    for x, y in corners:
        s.dot(x, y, 5, 'ink')
    s.text(236, 180, 'carry', 14, 'ink', 600, 'middle')

    s.head(472, 34, 'Taper')
    left, right, middle, width = 478, 854, 104, 32
    zone = 128
    x = np.linspace(left, right, 400)
    progress = np.clip(np.minimum((x - left) / zone, (right - x) / zone), 0, 1)
    profile = outline(progress, .75)
    y = middle + 12 * np.sin((x - left) / 74)
    held = right - zone
    solid = x <= held
    ribbon(s, np.stack([x[solid], y[solid]], 1), np.maximum(width * profile[solid], .6), 'ink')
    ribbon(s, np.stack([x[~solid], y[~solid]], 1), np.maximum(width * profile[~solid], .6), 'accent')
    bracket(s, held + 2, right, 158, 'accent')
    s.text((held + right) / 2, 178, 'held', 14, 'ink', 600, 'middle')
    base, high = 276, 70
    grid = np.linspace(0, 1, 90) ** 2
    for column, (label, exponent) in enumerate((('0', .12), ('0.5', .5), ('1', 1))):
        x0 = 478 + column * 130
        points = [(x0 + 96 * u, base - high * outline(u, exponent)) for u in grid]
        s.add(f'<path d="{polyline(points)}L{x0 + 96} {base}L{x0} {base}Z" {paint("select")}/>')
        s.path(polyline(points), 'accent', width=3)
        s.text(x0 + 88, base - 10, label, 14, 'ink', 600, 'end')
    s.save('stroke-input-spacing.svg')


def motion_kernel(amount, expression, rate=240):
    a = amount ** .01
    cutoff = rate * (1 - a) + a / 16
    wanted = rate / cutoff * (1 + 7 * expression)
    size = min(1024, max(2, 2 ** math.ceil(math.log2(math.ceil(wanted)))))
    span = min(wanted, size - 1)
    index = np.arange(int(span))
    phase = 2 * math.pi * index / span
    window = .35875 - .48829 * np.cos(phase) + .14128 * np.cos(2 * phase) - .01168 * np.cos(3 * phase)
    taps = np.sinc((index + 1 - span / 2) * 2 * cutoff / rate) * window
    centered = np.fft.fftshift(np.fft.irfft(np.abs(np.fft.rfft(taps, size)), size))
    return np.arange(size) - size // 2, centered / centered.sum()


def reflected(values, reach):
    head = 2 * values[0] - values[reach:0:-1]
    tail = 2 * values[-1] - values[-2:-reach - 2:-1]
    return np.concatenate([head, values, tail])


def destepped(points, support=12):
    gaps = np.r_[0, np.hypot(*np.diff(points, axis=0).T)]
    arc, result = np.cumsum(gaps), points.astype(float).copy()
    for index in range(1, len(points) - 1):
        radius = min(support, arc[index] - arc[0], arc[-1] - arc[index])
        away = arc - arc[index]
        near = np.abs(away) <= radius
        weight = 1 - np.abs(away[near]) / (radius + 1)
        if near.sum() < 4:
            continue
        powers = np.stack([away[near] ** power for power in range(3)], 1)
        fit = np.linalg.solve(powers.T @ (weight[:, None] * powers), powers.T @ (weight[:, None] * (points[near] - points[index])))
        along = fit[1] / np.hypot(*fit[1])
        shift = fit[0] @ along, fit[0] @ np.array([-along[1], along[0]])
        shift = np.clip(shift[0], -math.sqrt(.5), math.sqrt(.5)), np.clip(shift[1], -.5, .5)
        scale = np.clip((4 - max(gaps[index], gaps[index + 1])) / 2, 0, 1)
        result[index] += scale * (along * shift[0] + np.array([-along[1], along[0]]) * shift[1])
    return result


def ordered():
    s = Svg(880, 262, 'Filters of imported brushes', 'Left, two centered smoothing kernels, one plain and one longer that keeps more of the shape. Middle, samples reflected through the end point so that the smoothed line still ends there. Right, whole-pixel samples and the smooth line fitted through them.')
    for card, name in enumerate(('Motion', 'Ends', 'Pixel steps')):
        s.rect(card * 300, 0, 280, 262)
        s.head(card * 300 + 20, 34, name)
    for expression, tone, width in ((0, 'mid', 2.5), (1, 'accent', 3)):
        offset, weights = motion_kernel(.08, expression)
        shown = np.abs(offset) <= 72
        s.path(polyline(np.stack([140 + offset[shown] * 1.66, 208 - weights[shown] / weights.max() * 142], 1)), tone, width=width)
    s.path('M20 208H260', 'pale', width=1.5)
    for at in (-60, 0, 60):
        s.text(140 + at * 1.66, 236, f'{at / .24:.0f} ms'.replace('-', '−') if at else '0', 14, 'soft', 400, 'middle')

    rng = np.random.default_rng(5)
    along = np.linspace(0, 1, 22)
    samples = np.stack([330 + 150 * along, 206 - 92 * along ** 1.7], 1) + rng.normal(0, 3.4, (22, 2))
    reach = 7
    extended = reflected(samples, reach)
    smooth = np.stack([np.convolve(extended[:, axis], np.ones(2 * reach + 1) / (2 * reach + 1), 'valid') for axis in range(2)], 1)
    assert np.allclose(smooth[-1], samples[-1]) and np.allclose(smooth[0], samples[0])
    for x, y in samples:
        s.dot(x, y, 3.2, 'mid')
    for x, y in extended[-reach:]:
        ring(s, x, y, 3.4, 'mid', 'card', 1.6)
    s.path(polyline(smooth), 'accent', width=3)
    s.dot(*samples[-1], 5.5, 'hot')

    x = np.arange(0, 25)
    points = np.stack([x, np.round(9.4 - 6.8 * np.sin(x / 11.5) - x * .06)], 1)
    dense = [points[0]]
    for point in points[1:]:
        while np.hypot(*(point - dense[-1])) > 1.5:
            dense.append(dense[-1] + np.sign(point - dense[-1]) * [0, 1])
        dense.append(point)
    points = np.array(dense)
    placed = lambda values: np.stack([622 + values[:, 0] * 9.8, 74 + values[:, 1] * 15.5], 1)
    s.path(polyline(placed(points)), 'mid', width=2)
    for px, py in placed(points):
        s.dot(px, py, 3.2, 'mid')
    s.path(polyline(placed(destepped(points))), 'accent', width=3)
    s.save('stroke-input-ordered.svg')


if __name__ == '__main__':
    tail()
    smoothing()
    ordered()
    print(prediction())
    frames()
    spacing()

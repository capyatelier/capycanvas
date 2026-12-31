import math

import numpy as np

from kit import Svg, paint

WIDTH = 880
CHOOSE, SWITCH, OPEN = 6, 6, 160


def curve(points, close=False):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points) + ('Z' if close else '')


def clip_group(s, name, x, y, w, h, r=18):
    s.add(f'<clipPath id="{name}"><rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}"/></clipPath><g clip-path="url(#{name})">')


def direction(degrees):
    angle = math.radians(degrees)
    return np.array([math.cos(angle), math.sin(angle)])


def off_line(point, along):
    return abs(along[0] * point[1] - along[1] * point[0])


def hand_path(count, spacing):
    points, at = [np.zeros(2)], np.zeros(2)
    for step in range(count):
        travelled = step * spacing
        heading = -13 + 40 * math.exp(-travelled / 17) + 5 * math.sin(travelled / 15)
        at = at + spacing * direction(heading)
        points.append(at)
    return np.array(points)


def choice():
    s = Svg(WIDTH, 300, 'Choosing a perspective line', 'A pen path starts toward one line and then follows another. The stroke is moved to the closer line once it is ahead by more than 6 px.')
    lines = {'first': direction(17), 'final': direction(-13), 'upright': direction(90)}
    hand = hand_path(46, 3.5)
    reach = np.hypot(*hand.T)
    chosen_at = next(i for i, r in enumerate(reach) if r > CHOOSE)
    first = min(lines, key=lambda name: off_line(hand[chosen_at], lines[name]))
    switch_at = next(i for i in range(chosen_at, len(hand)) if off_line(hand[i], lines['first']) - off_line(hand[i], lines['final']) > SWITCH)
    print('choice', first, 'chosen at', reach[chosen_at], 'switch at', reach[switch_at])

    s.rect(0, 0, 540, 300)
    s.head(20, 34, 'On the canvas')
    unit, origin = 2.75, np.array([72., 176.])
    place = lambda point: origin + unit * np.array(point)
    clip_group(s, 'scene', 20, 52, 500, 228, 0)
    for name, along in lines.items():
        s.path(curve([place(-60 * along), place(200 * along)]), 'mid', width=1.5, dash='2 6')
    s.add('</g>')
    s.path(curve([place((0, 0)), place(lines['first'] * (hand[switch_at] @ lines['first']))]), 'warm', width=9)
    end = hand[-1] @ lines['final']
    s.path(curve([place((0, 0)), place(lines['final'] * end)]), 'hot', width=9)
    for index in range(switch_at, len(hand), 3):
        foot = lines['final'] * (hand[index] @ lines['final'])
        s.path(curve([place(hand[index]), place(foot)]), 'soft', width=1.5)
    s.path(curve([place(p) for p in hand]), 'ink', width=2)
    for index in range(switch_at, len(hand), 3):
        s.dot(*place(hand[index]), 3.2, 'ink')
    s.dot(*place(hand[switch_at]), 6, 'accent')
    x, y = place((0, 0))
    s.add(f'<circle cx="{x}" cy="{y}" r="{CHOOSE * unit}" {paint('none', 'soft')} stroke-width="1.5"/>')
    s.text(x - 12, y + 38, '6 px', 14, 'soft', 400, 'end')
    s.text(*(place(hand[20]) + (4, 34)), 'pen', 14, 'ink', 600)
    s.text(*(place(lines['final'] * 122) + (0, -18)), 'stroke', 14, 'ink', 600, 'middle')
    s.text(*(place(lines['first'] * 100) + (0, 34)), 'first choice', 14, 'soft', 400, 'middle')

    s.rect(556, 0, 324, 300)
    s.head(576, 34, 'Distance from each line')
    x0, y0, w, h, span, top = 606, 252, 226, 180, OPEN, 60
    s.path(f'M{x0} {y0 - h}V{y0}H{x0 + w}', 'mid', width=1.5)
    at = lambda r, d: (x0 + w * r / span, y0 - h * d / top)
    s.path(f'M{at(reach[switch_at], 0)[0]:.1f} {y0}V{y0 - h}', 'accent', width=1.5, dash='2 5')
    shown = [i for i in range(len(hand)) if off_line(hand[i], lines['first']) <= top]
    s.path(curve([at(reach[i], off_line(hand[i], lines['first'])) for i in shown]), 'mid', width=2.5)
    s.path(curve([at(reach[i], off_line(hand[i], lines['final'])) for i in range(len(hand))]), 'hot', width=2.5)
    ends = [at(reach[switch_at], off_line(hand[switch_at], lines[name])) for name in ('first', 'final')]
    s.path(curve(ends), 'accent', width=4)
    s.text(ends[0][0] + 10, (ends[0][1] + ends[1][1]) / 2 + 1, 'gap over 6 px', 14, 'accent', 600)
    s.text(x0 + w, y0 + 24, 'px from start', 14, 'soft', 400, 'end')
    s.text(x0, y0 + 24, '0', 14, 'soft', 400, 'middle')
    s.text(x0 - 8, y0 - h + 6, f'{top}', 14, 'soft', 400, 'end')
    s.save('rulers-choice.svg')


def ellipse_at(t, a, b):
    return np.array([a * math.cos(t), b * math.sin(t)])


def narrow(distance, low, high):
    ratio = 0.6180339887498949
    c, d = high - ratio * (high - low), low + ratio * (high - low)
    fc, fd = distance(c), distance(d)
    for _ in range(60):
        if fc < fd:
            high, d, fd = d, c, fc
            c = high - ratio * (high - low)
            fc = distance(c)
        else:
            low, c, fc = c, d, fd
            d = low + ratio * (high - low)
            fd = distance(d)
    return (low + high) / 2


def follow(last, point, a, b):
    distance = lambda t: float(np.sum((ellipse_at(t, a, b) - point) ** 2))
    here, probe = distance(last), 1e-4
    low, high = distance(last - probe), distance(last + probe)
    if low >= here and high >= here:
        return narrow(distance, last - probe, last + probe)
    sign = 1 if high < here and high <= low else -1
    before, now, value, step = last, last + sign * probe, min(low, high), probe
    for _ in range(512):
        step = min(2 * step, .05)
        ahead = now + sign * step
        reached = distance(ahead)
        if reached >= value:
            return narrow(distance, min(before, ahead), max(before, ahead))
        before, now, value = now, ahead, reached
    return now


def nearest(point, a, b):
    grid = np.linspace(0, math.tau, 7201)
    ring = np.stack([a * np.cos(grid), b * np.sin(grid)], 1)
    return ring[np.argmin(np.sum((ring - point) ** 2, 1))]


def ring_curve(r, hub):
    k = 1 - (r * hub) ** 2
    return hub * (1 - r * r) / k, r * (1 - hub * hub) / k, r * math.sqrt((1 - hub * hub) / k)


def ring_radius(x, y, hub):
    denominator = 1 - hub * x
    return math.hypot((x - hub) / denominator, math.sqrt(1 - hub * hub) * y / denominator)


def curves():
    s = Svg(WIDTH, 300, 'Curved guides', 'A pen drifting across a thin ellipse stays on the side it started on. Rings that are concentric in perspective. Straight lines bent by a fisheye.')
    card = 282.67
    lefts = [0, card + 16, 2 * (card + 16)]
    for left, title in zip(lefts, ('Following', 'Rings', 'Fisheye')):
        s.rect(left, 0, card, 300)
        s.head(left + 20, 34, title)

    a, b = 118, 34
    center = np.array([lefts[0] + card / 2, 172])
    s.path(curve([center + ellipse_at(t, a, b) for t in np.linspace(0, math.tau, 181)], True), 'mid', width=2)
    pen = [np.array([-100 + 200 * u, -52 + 66 * math.sin(math.pi * u) ** 1.4]) for u in np.linspace(0, 1, 15)]
    t = -math.pi + .55
    kept, jumped = [], []
    for point in pen:
        t = follow(t, point, a, b)
        kept.append(ellipse_at(t, a, b))
        jumped.append(nearest(point, a, b))
    wrong = [i for i in range(len(pen)) if np.hypot(*(kept[i] - jumped[i])) > 5]
    print('jumping samples', wrong)
    for index in wrong:
        s.path(curve([center + pen[index], center + jumped[index]]), 'mid', width=1.5, dash='2 5')
        s.dot(*(center + jumped[index]), 3.5, 'mid')
    for point, foot in zip(pen, kept):
        s.path(curve([center + point, center + foot]), 'soft', width=1.5)
    arc = np.linspace(math.atan2(kept[0][1] / b, kept[0][0] / a), math.atan2(kept[-1][1] / b, kept[-1][0] / a), 80)
    s.path(curve([center + ellipse_at(v, a, b) for v in arc]), 'hot', width=7)
    s.path(curve([center + p for p in pen]), 'ink', width=2)
    for point in pen:
        s.dot(*(center + point), 3, 'ink')
    s.text(center[0], 258, 'nearest point', 14, 'soft', 400, 'middle')
    s.text(center[0] - 100, 104, 'pen', 14, 'ink', 600, 'middle')

    hub, ra, rb = .5, 71, 66
    tilt = math.radians(-24)
    turn = np.array([[math.cos(tilt), -math.sin(tilt)], [math.sin(tilt), math.cos(tilt)]])
    center = np.array([lefts[1] + card / 2 + 24, 168])
    place = lambda x, y: center + turn @ np.array([x * ra, y * rb])
    touch = (-.18, -.42)
    chosen = ring_radius(*touch, hub)
    for r in (.2, .4, .6, .8, 1, 1.2, chosen):
        x, rx, ry = ring_curve(r, hub)
        line = [place(x + rx * math.cos(v), ry * math.sin(v)) for v in np.linspace(0, math.tau, 121)]
        tone, width = ('hot', 6) if r == chosen else ('accent', 3) if r == 1 else ('mid', 1.5)
        s.path(curve(line, True), tone, width=width)
    s.dot(*place(hub, 0), 4.5, 'accent')
    s.dot(*place(*touch), 5, 'ink')
    print('ring', chosen, 'centers', [round(ring_curve(r, hub)[0], 3) for r in (.2, .6, 1, 1.2)])

    center, radius, bend = np.array([lefts[2] + card / 2, 172]), 108, .9
    focal = 2 * radius / (math.pi * bend)
    far = focal * math.tan(min(radius / focal, math.pi / 2 - 1e-4))
    s.dot(*center, radius, 'well', .35)

    def bent(x, y):
        r = math.hypot(x, y)
        return center + np.array([x, y]) * (focal * math.atan(r / focal) / r if r > 1e-7 else 1)
    gap = 62
    for offset in range(-6, 7):
        across = offset * gap
        limit = math.sqrt(max(far * far - across * across, 0))
        run = [focal * math.tan(v) for v in np.linspace(-math.atan(limit / focal), math.atan(limit / focal), 90)]
        if limit <= 0:
            continue
        s.path(curve([bent(v, across) for v in run]), 'mid', width=1.5)
        s.path(curve([bent(across, v) for v in run]), 'mid', width=1.5)
    turned = math.radians(-32)
    run = [focal * math.tan(v) for v in np.linspace(-1.41, 1.41, 160)]
    line = [bent(v * math.cos(turned) - 74 * math.sin(turned), v * math.sin(turned) + 74 * math.cos(turned)) for v in run]
    line = [p for p in line if np.hypot(*(p - center)) <= radius]
    s.path(curve(line), 'hot', width=6)
    s.add(f'<circle cx="{center[0]:.1f}" cy="{center[1]}" r="{radius}" {paint('none', 'accent')} stroke-width="3"/>')
    s.save('rulers-curves.svg')


def copies(axis, sections):
    section = math.tau / sections
    for k in range(sections):
        if k % 2:
            angle = 2 * axis + (k + 1) * section
            yield np.array([[math.cos(angle), math.sin(angle)], [math.sin(angle), -math.cos(angle)]])
        else:
            angle = k * section
            yield np.array([[math.cos(angle), -math.sin(angle)], [math.sin(angle), math.cos(angle)]])


def raised_cosine(x, r):
    return np.where(np.abs(x) < r, .5 + .5 * np.cos(np.pi * x / r), 0)


def symmetry():
    s = Svg(WIDTH, 344, 'Symmetry copies', 'One stroke in a section repeated in seven more, every second one mirrored. The copies of one contact are stored together, and the strongest one paints where they overlap.')
    s.rect(0, 0, 400, 344)
    s.head(20, 34, 'Eight sections', 'mirror')
    center, reach, sections, axis = np.array([200., 188.]), 134, 8, -math.pi / 2
    section = math.tau / sections
    for k in range(1, sections, 2):
        a, b = axis + k * section, axis + (k + 1) * section
        ends = [center + reach * np.array([math.cos(v), math.sin(v)]) for v in (a, b)]
        s.path(f'M{center[0]} {center[1]}L{ends[0][0]:.1f} {ends[0][1]:.1f}A{reach} {reach} 0 0 1 {ends[1][0]:.1f} {ends[1][1]:.1f}Z', 'none', 'well', 0, opacity=.6)
    for k in range(sections):
        s.path(curve([center, center + reach * np.array([math.cos(axis + k * section), math.sin(axis + k * section)])]), 'accent', width=1.5)
    drawn = []
    for u in np.linspace(0, 1, 90):
        radius = 26 + 84 * u
        angle = axis + section * (.5 + .4 * math.sin(2.2 * math.pi * u + .3))
        drawn.append(radius * np.array([math.cos(angle), math.sin(angle)]))
    for k, copy in reversed(list(enumerate(copies(axis, sections)))):
        s.path(curve([center + copy @ p for p in drawn]), 'hot', width=6, opacity=1 if k == 0 else .5)
        middle = axis + section * (k + .5)
        x, y = center + (reach - 12) * np.array([math.cos(middle), math.sin(middle)])
        s.text(x, y + 5, f'{k}', 14, 'ink', 700 if k == 0 else 400, 'middle')

    s.rect(416, 0, 464, 118)
    s.head(436, 34, 'Contacts', 'in stroke order')
    cell, gap, top = 20, 3, 58
    run = sections * cell + (sections - 1) * gap
    for group in range(2):
        left = 436 + group * (run + 22)
        for k in range(sections):
            x = left + k * (cell + gap)
            s.rect(x, top, cell, cell, 'hot' if k == 0 else 'warm', 5)
        s.math(left + run / 2, top + 44, '*i*' if group == 0 else '*i* + 1', 15, 'middle')
    s.path(f'M{436 + 2 * run + 34} {top + 10}h26', 'mid', width=3, dash='1 8')

    s.rect(416, 134, 464, 210)
    s.head(436, 168, 'Paint across an axis')
    x0, y0, w, h, r, shift, flow = 446, 316, 270, 122, 70, 17, .65
    xs = np.linspace(-100, 100, 201)
    at = lambda x, v: (x0 + w * (x + 100) / 200, y0 - h * v)
    own, other = flow * raised_cosine(xs + shift, r), flow * raised_cosine(xs - shift, r)
    both, strongest = 1 - (1 - own) * (1 - other), np.maximum(own, other)
    s.path(f'M{x0} {y0}H{x0 + w}', 'mid', width=1.5)
    s.path(curve([at(0, 0), at(0, 1.02)]), 'accent', width=1.5)
    s.path(curve([at(x, v) for x, v in zip(xs, strongest)] + [at(100, 0), at(-100, 0)], True), 'none', 'warm', 0, opacity=.7)
    s.path(curve([at(x, v) for x, v in zip(xs, both)]), 'soft', width=2, dash='2 6')
    s.path(curve([at(x, v) for x, v in zip(xs, strongest)]), 'hot', width=3)
    for tone, y, name, dash in (('soft', 222, 'added up', '2 6'), ('hot', 252, 'strongest', None)):
        s.path(f'M736 {y}h30', tone, width=3 if dash is None else 2, dash=dash)
        s.text(776, y + 5, name, 14, 'ink')
    print('at the axis', float(both[100]), float(strongest[100]))
    s.save('rulers-symmetry.svg')


def face_map(left, right, middle, corner):
    depth = math.sqrt(-(left - middle) * (right - middle))
    column = lambda x: np.array([x, 0, 1]) / math.sqrt((x - middle) ** 2 + depth * depth)
    return np.stack([column(left), column(right), np.array([corner[0], corner[1], 1])], 1), depth


def clip_convex(points, inside):
    out = []
    for i, p in enumerate(points):
        q = points[(i + 1) % len(points)]
        dp, dq = inside(p), inside(q)
        if dp >= 0:
            out.append(p)
        if (dp < 0) != (dq < 0):
            out.append(p + (q - p) * (dp / (dp - dq)))
    return out


def grid():
    s = Svg(WIDTH, 316, 'A grid from two vanishing points', 'Two vanishing points see the eye at a right angle, which gives its distance. The floor grid it produces stops each line where the next one would be closer than 4 px.')
    s.rect(0, 0, 330, 316)
    s.head(20, 34, 'Camera')
    unit, left, right, middle = 1, -92, 170, 0
    depth = math.sqrt(-(left - middle) * (right - middle))
    ox, oy = 126, 92
    spot = lambda x, y: np.array([ox + unit * x, oy + unit * y])
    radius = (right - left) / 2
    start, end, eye, foot = spot(left, 0), spot(right, 0), spot(middle, depth), spot(middle, 0)
    s.path(f'M{start[0]} {start[1]}A{radius} {radius} 0 0 0 {end[0]} {end[1]}', 'mid', width=1.5, dash='2 6')
    s.path(f'M20 {oy}H310', 'mid', width=2)
    s.path(curve([start, eye, end]), 'accent', width=2.5)
    s.path(curve([foot, eye]), 'soft', width=2)
    toward = [(p - eye) / np.hypot(*(p - eye)) * 16 for p in (start, end)]
    s.path(curve([eye + toward[0], eye + toward[0] + toward[1], eye + toward[1]]), 'accent', width=2)
    for point, tone in ((start, 'accent'), (end, 'accent'), (foot, 'ink'), (eye, 'ink')):
        s.dot(*point, 5, tone)
    for point, name in ((start, 'l'), (foot, 'm'), (end, 'r')):
        s.math(point[0], point[1] - 14, f'*{name}*', 17, 'middle')
    s.math(foot[0] + 10, (foot[1] + eye[1]) / 2 + 4, '*d*', 17)
    s.math(165, 288, '*d*² = (*m* − *l*)(*r* − *m*)', 17, 'middle')

    x0, y0, w, h, zoom = 346, 0, 534, 316, 2
    s.rect(x0, y0, w, h)
    s.head(x0 + 20, 34, 'Floor')
    horizon, inner, top = 74, 18, 54
    page = (x0 + inner, top, x0 + w - inner, h - inner)
    vl, vr, vm = -230, 330, 0
    px, py = x0 + w / 2 - 30, horizon
    doc = lambda x, y: (np.array([x, y]) - (px, py)) / zoom
    draw = lambda p: np.array([px, py]) + zoom * np.array(p)
    corner = doc(px + 10, h - 60)
    forward, _ = face_map(vl, vr, vm, corner)
    inverse = np.linalg.inv(forward)
    scale = max(np.hypot(*(forward[:2, axis] - forward[2, axis] * corner)) for axis in range(2))
    size, gap = 19 / scale, 4
    bounds = [doc(*p) for p in ((page[0], page[1]), (page[2], page[1]), (page[2], page[3]), (page[0], page[3]))]
    weight = lambda p: inverse[2] @ np.array([p[0], p[1], 1])
    visible = clip_convex(bounds, lambda p: weight(p) - 1 / 1024)
    s.shape(((page[0], page[1]), (page[2], page[1]), (page[2], page[3]), (page[0], page[3])), 'none', 10, 'pale', 1.5)
    clip_group(s, 'page', page[0], page[1], page[2] - page[0], page[3] - page[1], 10)
    s.path(f'M{page[0]} {horizon}H{page[2]}', 'accent', width=2)
    cuts, counts = [], [0, 0]
    for axis in range(2):
        flat = [(inverse[axis] @ np.array([*p, 1])) / weight(p) for p in visible]
        for k in range(math.ceil(min(flat) / size), math.floor(max(flat) / size) + 1):
            line = inverse[axis] - k * size * inverse[2]
            limit = max(1 / 1024, gap * math.hypot(line[0], line[1]) / size)
            shown = clip_convex(visible, lambda p: weight(p) - limit)
            hits = []
            for i, p in enumerate(shown):
                q = shown[(i + 1) % len(shown)]
                dp, dq = line @ np.array([*p, 1]), line @ np.array([*q, 1])
                if (dp < 0) != (dq < 0):
                    hits.append(p + (q - p) * (dp / (dp - dq)))
            if len(hits) != 2 or np.hypot(*(hits[1] - hits[0])) < 2:
                continue
            counts[axis] += 1
            chosen = axis == 0 and k == 5
            s.path(curve([draw(p) for p in hits]), 'hot' if chosen else 'mid', width=3 if chosen else 1.25)
            cuts += [(draw(p), chosen) for p in hits if abs(weight(p) - limit) < 1e-9 and page[0] + 5 < draw(p)[0] < page[2] - 5]
    s.add('</g>')
    for point, chosen in cuts:
        s.dot(*point, 5 if chosen else 2.2, 'hot')
    print('grid lines', counts, 'cut ends', len(cuts))
    s.save('rulers-grid.svg')


choice()
curves()
symmetry()
grid()

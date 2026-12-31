import math

from kit import Svg, box

CHORD_MS = 500


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def chord():
    s = Svg(880, 344, 'When a second finger lands', 'Four timelines over 700 ms. A stroke goes on when a second finger lands after 500 ms. It is withdrawn when one lands at 180 ms, and both fingers move the view. A two-finger tap counts when its last finger lifts, and the next tap can land before that.')
    s.rect(0, 0, 880, 344)
    left, right, top, bottom = 190, 852, 20, 300
    at = lambda ms: left + (right - left) * ms / 700
    s.rect(left, top, at(CHORD_MS) - left, bottom - top, 'well', 14)
    for ms in range(0, 700, 100):
        s.text(at(ms), 324, str(ms), 14, 'soft', anchor='middle')
    s.text(right, 324, '700 ms', 14, 'soft', anchor='end')

    def contact(y, start, end, tone, landing=None):
        s.rect(at(start), y - 6, at(end) - at(start), 12, tone, 6)
        s.dot(at(start) + 6, y, 10, 'well' if start < CHORD_MS else 'card')
        s.dot(at(start) + 6, y, 7.5, landing or tone)

    def tap(y, contacts):
        for offset, (start, end) in zip((-10, 10), contacts):
            contact(y + offset, start, end, 'accent')
        lift = at(max(end for _, end in contacts)) + 6
        s.path(f'M{lift:.1f} {y - 15}V{y + 15}', 'hot', width=3)
        s.text(lift + 11, y + 5, 'Undo', 15, 'ink', 600)

    s.label(24, 59, 'Stroke')
    contact(44, 0, 700, 'hot')
    contact(64, 560, 700, 'mid')
    s.label(24, 119, 'Move the view')
    s.rect(at(170), 98, right - at(170), 12, 'accent', 6)
    contact(104, 0, 186, 'warm', 'hot')
    contact(124, 180, 700, 'accent')
    s.label(24, 179, 'Tap')
    tap(174, ((0, 135), (30, 170)))
    s.label(24, 257, 'Two taps')
    tap(232, ((0, 140), (30, 175)))
    tap(272, ((160, 295), (188, 328)))
    s.save('gestures-chord.svg')


def similarity(a0, a1, b0, b1):
    p, q = [(m + n) / 2 for m, n in zip(a0, a1)], [(m + n) / 2 for m, n in zip(b0, b1)]
    u, v = (a1[0] - p[0], a1[1] - p[1]), (b1[0] - q[0], b1[1] - q[1])
    scale = math.hypot(*v) / math.hypot(*u)
    turn = math.atan2(u[0] * v[1] - u[1] * v[0], u[0] * v[0] + u[1] * v[1])
    cos, sin = scale * math.cos(turn), scale * math.sin(turn)
    return p, q, lambda x, y: (q[0] + cos * (x - p[0]) - sin * (y - p[1]), q[1] + sin * (x - p[0]) + cos * (y - p[1]))


def catch(degrees, hold=3, reach=10):
    distance = abs(degrees)
    if distance <= hold:
        return 0
    if distance >= reach:
        return degrees
    t = (distance - hold) / (reach - hold)
    return math.copysign(t * t * ((2 * reach + hold) - (reach + hold) * t), degrees)


def transform():
    s = Svg(880, 316, 'Two fingers move, turn and scale the view', 'Two contacts spread, turn and move from the gray sheet to the large one. The same two points of the canvas stay under them. A second plot shows the view held level until the fingers have turned 3 degrees and catching up with them at 10 degrees.')
    s.rect(0, 0, 548, 316)
    x0, y0, cell = 30, 178, 25
    columns, lines = 6, 4
    w, h = columns * cell, lines * cell
    a0, a1 = (x0 + cell, y0 + 3 * cell), (x0 + 5 * cell, y0 + cell)
    middle = (376, 158)
    length, angle = 1.78 * math.dist(a0, a1) / 2, math.atan2(a1[1] - a0[1], a1[0] - a0[0]) - math.radians(14)
    reach = (length * math.cos(angle), length * math.sin(angle))
    b0, b1 = (middle[0] - reach[0], middle[1] - reach[1]), (middle[0] + reach[0], middle[1] + reach[1])
    p, q, move = similarity(a0, a1, b0, b1)

    def sheet(place, radius):
        s.shape([place(*point) for point in box(x0, y0, w, h)], 'well', radius)
        for step in range(1, columns):
            s.path(polyline([place(x0 + cell * step, y0), place(x0 + cell * step, y0 + h)]), 'card', width=2)
        for step in range(1, lines):
            s.path(polyline([place(x0, y0 + cell * step), place(x0 + w, y0 + cell * step)]), 'card', width=2)

    sheet(lambda x, y: (x, y), 10)
    sheet(move, 17)
    s.arrow('M194 206H234')
    for start, end, tone in ((a0, a1, 'soft'), (b0, b1, 'accent')):
        s.path(polyline([start, end]), tone, width=2.5)
        for point in (start, end):
            s.dot(*point, 11, tone)
    s.dot(*p, 5, 'soft')
    s.dot(*q, 5, 'accent')
    s.math(p[0] - 4, p[1] - 12, '*p*', anchor='end')
    s.math(p[0] + 26, p[1] - 22, '*u*', anchor='end')
    s.math(q[0] - 6, q[1] - 14, '*q*', anchor='end')
    s.math((q[0] + b1[0]) / 2 - 12, (q[1] + b1[1]) / 2 - 8, '*v*', anchor='end')
    s.rect(564, 0, 316, 316)
    s.head(584, 34, 'Snapping')
    left, base, unit = 612, 270, 15.5
    limit = 14
    s.path(f'M{left} {base - limit * unit}V{base}H{left + limit * unit}', 'mid', width=2)
    s.path(polyline([(left, base), (left + limit * unit, base - limit * unit)]), 'mid', width=2, dash='2 6')
    s.path(polyline([(left + turn * unit / 20, base - catch(turn / 20) * unit) for turn in range(limit * 20 + 1)]), 'accent', width=3.5)
    for turn in (3, 10):
        s.path(f'M{left + turn * unit} {base}V{base + 6}', 'mid', width=2)
        s.text(left + turn * unit, base + 24, f'{turn}°', 14, 'soft', anchor='middle')
    s.dot(left + 10 * unit, base - 10 * unit, 5.5, 'accent')
    s.dot(left + 3 * unit, base, 5.5, 'accent')
    s.text(left + limit * unit, base - 12, 'fingers', 14, 'soft', anchor='end')
    s.text(left + 12, base - limit * unit + 18, 'view', 14, 'soft')
    s.save('gestures-transform.svg')


ZONES = {'Right hand': (270, 390), 'Left hand': (100, 270), 'Unknown': (210, 330)}


def palm():
    s = Svg(880, 252, 'The palm zone around the pen', 'Three windows with the pen in the middle and a sector of a circle where touches are ignored. It lies to the lower right for a right hand, to the left for a left hand and below the pen when the hand is unknown. A finger outside the sector works.')
    contacts = {'Right hand': (((34, 38), 13), ((52, 14), 8)), 'Left hand': (((-34, 38), 13), ((-52, 10), 8)), 'Unknown': (((10, 50), 13), ((-22, 40), 8))}
    fingers = {'Right hand': (-84, -34), 'Left hand': (84, -34), 'Unknown': (-84, -34)}
    width = (880 - 32) / 3
    for index, (name, (start, end)) in enumerate(ZONES.items()):
        x = index * (width + 16)
        s.rect(x, 0, width, 252)
        s.head(x + 20, 34, name)
        screen_w, screen_h = width - 40, 178
        s.rect(x + 20, 52, screen_w, screen_h, 'well', 14)
        cx, cy, radius = x + width / 2, 52 + screen_h / 2 - 6, screen_h * .4
        arc = [(cx + radius * math.cos(math.radians(a)), cy - radius * math.sin(math.radians(a))) for a in range(start, end + 1, 2)]
        s.path(polyline([(cx, cy), *arc]) + 'Z', 'warm', 'warm', 6)
        for (dx, dy), size in contacts[name]:
            s.dot(cx + dx, cy + dy, size, 'hot')
        s.dot(cx + fingers[name][0], cy + fingers[name][1], 10, 'accent')
        s.dot(cx, cy, 6, 'ink')
    s.save('gestures-palm.svg')


def fit_progress(t):
    rest = 1 - t
    return 1 - rest**2 * (1 - 1.9 * t * rest), .25 * t + t**4 * (4 - 3.25 * t)


def restore_progress(t):
    rest = 1 - t
    return 1 - rest**3, 1 - rest**3 + t * rest**5


def flight():
    s = Svg(880, 300, 'A quick pinch flies in a straight line', 'The camera seen from the side above the canvas. From close to the canvas it backs away along a straight line until the whole canvas fits. Dots mark equal steps in time. A second plot shows zoom and turn over the 100 to 400 ms of the flight.')
    s.rect(0, 0, 548, 300)
    ground, canvas_left, canvas_right = 262, 92, 520
    center, focal = (canvas_left + canvas_right) / 2, 1.9
    high = (canvas_right - canvas_left) / focal
    near = (422, high / 5)
    far = (center, high)

    def camera(t):
        progress = fit_progress(t)[0]
        depth = near[1] * (far[1] / near[1]) ** progress
        travel = (depth - near[1]) / (far[1] - near[1])
        return near[0] + (far[0] - near[0]) * travel, depth

    def view(x, depth, tone, opacity):
        half = depth * focal / 2
        s.path(polyline([(x, ground - depth), (x - half, ground), (x + half, ground)]) + 'Z', 'none', tone, 0, opacity=opacity)

    view(*far, 'well', 1)
    view(*near, 'select', 1)
    s.path(f'M{canvas_left} {ground}H{canvas_right}', 'soft', width=4)
    s.arrow(f'M64 {ground}V{ground - high:.1f}')
    s.text(78, ground - high + 14, '1/zoom', 14, 'soft')
    s.path(polyline([(near[0], ground - near[1]), (far[0], ground - far[1])]), 'accent', width=2.5)
    for step in range(11):
        x, depth = camera(step / 10)
        s.dot(x, ground - depth, 5 if step % 10 else 8, 'accent')
    s.rect(564, 0, 316, 300)
    left, base, w, h = 592, 254, 260, 222
    s.path(f'M{left} {base - h}V{base}H{left + w}', 'mid', width=2)
    for part, tone in ((1, 'mid'), (0, 'accent')):
        s.path(polyline([(left + w * t / 100, base - h * fit_progress(t / 100)[part]) for t in range(101)]), tone, width=3.5)
    s.label(left + 50, base - h + 26, 'Zoom')
    s.label(left + 172, base - 60, 'Turn')
    s.text(left + w, base + 24, 'time', 14, 'soft', anchor='end')
    s.save('gestures-flight.svg')


if __name__ == '__main__':
    chord()
    transform()
    palm()
    flight()

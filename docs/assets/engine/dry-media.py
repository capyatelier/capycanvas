import math

import numpy as np
from kit import Svg, paint

ACROSS = 880
CHARCOAL = dict(relief=(.09, .15, .6), width=.05, strength=1.6, loading=.55)
CRAYON = dict(relief=(0, .3, .3), width=.3)
SEVEN_NODES = (-.9491079123427585, -.7415311855993945, -.4058451513773972, 0, .4058451513773972, .7415311855993945, .9491079123427585)


def smoothstep(value):
    t = np.clip(value, 0, 1)
    return t * t * (3 - 2 * t)


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def recess(q, relief):
    return relief[0] + relief[1] * q + relief[2] * q * q


def paper_depth(height, strength):
    return .5 - np.clip(.5 + strength * (height - .5), 0, 1)


def engagement(q, pressure, depth, medium):
    return smoothstep((.5 * pressure - depth - (1 + depth / 4) * recess(q, medium['relief'])) / medium['width'])


def released(pressure, loading):
    hardness = 1 - (1 - loading) ** 2
    return 1 - hardness + hardness * pressure ** 2


def grip(pressure):
    return .12 + .88 * pressure ** 3


def next_dose(dose, added, full, pressure):
    within = np.minimum(added, np.maximum(full - dose, 0))
    return dose + within + grip(pressure) * (added - within)


def line_exposure(offset, start, end, pressure, depth, medium, steps=600):
    half = np.sqrt(np.maximum(1 - offset ** 2, 0))
    low, high = np.clip(start, -half, half), np.clip(end, -half, half)
    total = 0
    for step in range(steps):
        along = low + (high - low) * (step + .5) / steps
        total = total + engagement(offset ** 2 + along ** 2, pressure, depth, medium)
    return total / steps * (high - low) / np.maximum(2 * half, 1e-9)


def paper_heights(count, seed):
    noise = np.random.default_rng(seed).standard_normal(count + 8)
    blurred = np.convolve(noise, (.25, .8, .8, .25), 'same')[4:-4]
    ranks = np.argsort(np.argsort(blurred))
    spread = (ranks + .5) / count
    return .5 + .34 * np.sign(spread - .5) * np.abs(2 * spread - 1) ** 1.3


def shaded_cell(s, x, y, side, alpha, radius=4):
    s.add(f'<rect x="{x:.1f}" y="{y:.1f}" width="{side}" height="{side}" rx="{radius}" {paint("well")}/>')
    if alpha > .02:
        s.add(f'<rect x="{x:.1f}" y="{y:.1f}" width="{side}" height="{side}" rx="{radius}" {paint("hot")} fill-opacity="{alpha:.2f}"/>')


def contact():
    s = Svg(ACROSS, 306, 'A recess against a height map',
            'Cross-section of a charcoal tip over a row of paper texels at a light and a firm pressure. Texels that rise into the tip receive pigment. At light pressure they are a few crests under the middle. At firm pressure they reach almost to the edge.')
    count, pitch, bar, base, unit = 24, 16.5, 13, 226, 142
    heights = np.clip(.5 + CHARCOAL['strength'] * (paper_heights(count, 21) - .5), .04, 1)
    across = (np.arange(count) + .5) / count * 2 - 1
    for index, pressure in enumerate((.35, .9)):
        left = index * 450
        s.rect(left, 0, 430, 306)
        s.math(left + 20, 32, f'*p* = {pressure}')
        first = left + (430 - count * pitch) / 2
        place = lambda u, z: (first + (u + 1) / 2 * count * pitch, base - unit * z)
        fine = np.linspace(-1, 1, 121)
        surface = lambda u: .5 - (.5 * pressure - recess(u * u, CHARCOAL['relief'])) / (1 + recess(u * u, CHARCOAL['relief']) / 4)
        curve = [place(u, surface(u)) for u in fine]
        for u, height in zip(across, heights):
            x = place(u, 0)[0] - bar / 2
            top = unit * height
            s.rect(x, base - top, bar, top, 'mid', 4)
        s.add(f'<path d="{polyline(curve)}L{curve[-1][0]:.1f} {base - unit * 1.22:.1f}Q{curve[-1][0]:.1f} {base - unit * 1.27:.1f} {curve[-1][0] - 7:.1f} {base - unit * 1.27:.1f}'
              f'H{curve[0][0] + 7:.1f}Q{curve[0][0]:.1f} {base - unit * 1.27:.1f} {curve[0][0]:.1f} {base - unit * 1.22:.1f}Z" {paint("select")} fill-opacity=".62"/>')
        s.path(polyline(curve), 'accent', width=2.5)
        for u, height in zip(across, heights):
            x = place(u, 0)[0] - bar / 2
            reach = height - surface(u)
            if reach > .012:
                s.rect(x, base - unit * height, bar, max(unit * reach, 5), 'hot', 4)
            depth = .5 - height
            alpha = 1 - math.exp(-6 * float(engagement(u * u, pressure, depth, CHARCOAL)) * released(pressure, CHARCOAL['loading']))
            shaded_cell(s, x, base + 26, bar, alpha)
        s.label(left + 215, base - unit * 1.27 + 24, 'tip', 'middle')
        s.text(left + 215, base + 64, 'pigment', 14, anchor='middle')
    s.save('dry-media-contact.svg')


def sweep():
    s = Svg(ACROSS, 330, 'One integral per chord',
            'Left, a pixel crosses the tip, drawn as a unit disc, along a chord. An outer ring where contact is partial surrounds an inner disc of full contact. Right, the contact along that chord is two polynomial ramps, each with seven quadrature nodes, and a flat part between them.')
    relief, width = CRAYON['relief'], CRAYON['width']
    gap = .4
    solve = lambda height: 2 * height / (relief[1] + math.sqrt(relief[1] ** 2 + 4 * relief[2] * height))
    outer, inner = math.sqrt(solve(gap)), math.sqrt(solve(gap - width))
    offset = .34
    half, on, full = (math.sqrt(r * r - offset * offset) for r in (1, outer, inner))
    s.rect(0, 0, 330, 330)
    cx, cy, radius = 165, 168, 128
    for size, tone in ((1, 'well'), (outer, 'warm'), (inner, 'hot')):
        s.dot(cx, cy, radius * size, tone)
    y = cy + offset * radius
    s.path(f'M20 {y:.1f}H{cx - half * radius:.1f}M{cx + half * radius:.1f} {y:.1f}H304', 'mid', width=2, dash='2 6')
    s.path(f'M{cx - half * radius:.1f} {y:.1f}H{cx + half * radius:.1f}', 'ink', width=3)
    vertices = (-.98, -.62, -.2, .33, .89)
    for vertex in vertices:
        s.dot(cx + vertex * radius if abs(vertex) < half else cx - half * radius - 8, y, 5, 'ink')
        s.dot(cx + vertex * radius if abs(vertex) < half else cx - half * radius - 8, y, 2.4, 'card')
    s.math(cx, cy - 12, '*C* = 1', 16, 'middle')
    s.rect(350, 0, 530, 330)
    left, right, base, top = 392, 838, 250, 66
    place = lambda along, value: (left + (along + half) / (2 * half) * (right - left), base - value * (base - top))
    contact_at = lambda along: smoothstep((gap - recess(offset ** 2 + along ** 2, relief)) / width)
    for low, high, tone in ((-on, -full, 'warm'), (-full, full, 'hot'), (full, on, 'warm')):
        points = [place(a, float(contact_at(a))) for a in np.linspace(low, high, 50)]
        s.add(f'<path d="{polyline(points)}L{points[-1][0]:.1f} {base}L{points[0][0]:.1f} {base}Z" {paint(tone)}/>')
    s.path(f'M{left} {base}H{right}', 'mid')
    s.path(polyline([place(a, float(contact_at(a))) for a in np.linspace(-half, half, 200)]), 'ink', width=2.5)
    for low, high in ((-on, -full), (full, on)):
        middle, reach = (low + high) / 2, (high - low) / 2
        for node in SEVEN_NODES:
            x, value = place(middle + node * reach, float(contact_at(middle + node * reach)))
            s.path(f'M{x:.1f} {base}V{value:.1f}', 'ink', width=1.2, opacity=.45)
            s.dot(x, value, 4, 'accent')
    for vertex in vertices[1:]:
        x = place(vertex, 0)[0]
        s.dot(x, base, 5, 'ink')
        s.dot(x, base, 2.4, 'card')
    s.text((place(-on, 0)[0] + place(-full, 0)[0]) / 2, 44, '7 nodes', 14, 'accent', 600, 'middle')
    s.text((place(on, 0)[0] + place(full, 0)[0]) / 2, 44, '7 nodes', 14, 'accent', 600, 'middle')
    s.text(place(0, 0)[0], 44, 'length', 14, 'ink', 600, 'middle')
    s.path(f'M{left} {base + 24}V{base + 32}H{right}V{base + 24}', 'soft')
    s.math((left + right) / 2, base + 56, 'chord ℓ', 15, 'middle')
    s.save('dry-media-sweep.svg')


def layers():
    s = Svg(ACROSS, 336, 'The first pass in full, then a share',
            'Left, a row of paper texels after 1, 4 and 16 light passes and after one firm pass. Light passes darken the crests and leave the valleys empty. The firm pass reaches most valleys. Right, opacity on one texel against the number of passes, with a dashed line for plain addition.')
    light, firm = .3, .9
    count, pitch, side = 30, 13.6, 11.5
    heights = np.clip(.5 + CHARCOAL['strength'] * (paper_heights(count, 8) - .5), .06, 1)
    depths = .5 - heights
    passes = lambda pressure: np.array([float(line_exposure(np.float64(0), -1, 1, pressure, depth, CHARCOAL)) for depth in depths]) * released(pressure, CHARCOAL['loading']) * 6
    s.rect(0, 0, 520, 336)
    first, base = 88, 108
    for index, height in enumerate(heights):
        s.rect(first + index * pitch, base - 84 * height, side, 84 * height, 'mid', 4)
    s.text(20, base - 4, 'paper')
    rows = ((1, light), (4, light), (16, light), (1, firm))
    for row, (repeats, pressure) in enumerate(rows):
        top = base + 24 + row * 36 + (26 if row == 3 else 0)
        full = passes(pressure)
        doses = np.where(full > 0, full * (1 + (repeats - 1) * grip(pressure)), 0)
        for index, dose in enumerate(doses):
            shaded_cell(s, first + index * pitch, top, side, 1 - math.exp(-dose))
            shaded_cell(s, first + index * pitch, top + side + 2, side, 1 - math.exp(-dose))
        s.label(20, top + 18, f'{repeats} ×')
    s.math(20, base + 24 + 2 * 36 + 40, f'*p* = {light}', 14)
    s.math(20, base + 24 + 3 * 36 + 26 + 40, f'*p* = {firm}', 14)
    s.rect(540, 0, 340, 336)
    left, right, bottom, top = 588, 852, 272, 52
    most = 12
    place = lambda n, alpha: (left + (n - 1) / (most - 1) * (right - left), bottom - alpha * (bottom - top))
    s.path(f'M{left} {bottom}H{right}', 'mid')
    s.path(f'M{left} {top}H{right}', 'pale', dash='2 6')
    s.text(left - 12, top + 5, '1', 14, anchor='end')
    s.text(left - 12, bottom + 5, '0', 14, anchor='end')
    s.math(left - 12, top + .68 * (bottom - top), '*α*', 16, 'end')
    s.text((left + right) / 2, bottom + 38, 'passes', 14, anchor='middle')
    texel = .5 - .55
    curves = []
    for pressure in (.25, .5):
        full = 6 * released(pressure, CHARCOAL['loading']) * float(line_exposure(np.float64(0), -1, 1, pressure, texel, CHARCOAL))
        curves.append((pressure, full))
    pressure, full = curves[0]
    s.path(polyline([place(n, 1 - math.exp(-full * n)) for n in np.linspace(1, most, 60)]), 'soft', width=2, dash='2 6')
    for pressure, full in curves:
        s.path(polyline([place(n, 1 - math.exp(-full * (1 + (n - 1) * grip(pressure)))) for n in np.linspace(1, most, 60)]), 'hot', width=3)
        for n in range(1, most + 1):
            s.dot(*place(n, 1 - math.exp(-full * (1 + (n - 1) * grip(pressure)))), 3.6, 'hot')
        x, y = place(8.2, 1 - math.exp(-full * (1 + 7.2 * grip(pressure))))
        s.math(x, y + 26, f'*p* = {pressure}', 14)
    s.save('dry-media-layers.svg')


def corner_doses(cells, reach, pressure, depth, medium, completed):
    spots = (np.arange(cells) + .5) / cells * 2 * reach - reach
    x, y = np.meshgrid(spots, spots)
    x, y = x - .25 * reach, y + .25 * reach
    loading = released(pressure, medium['loading']) * 6
    half_line = lambda across, along: line_exposure(across, -50, along, pressure, depth, medium, 300)
    whole = lambda across: line_exposure(across, -50, 50, pressure, depth, medium, 300)
    arriving, leaving = half_line(y, -x), half_line(x, y)
    first, second = whole(y), whole(x)
    dose = next_dose(np.zeros_like(x), arriving * loading, first * loading, pressure)
    dose = next_dose(dose, leaving * loading, second * loading, pressure)
    if completed:
        inside = x * x + y * y
        window = np.where(inside <= 1, engagement(inside, pressure, depth, medium), 0)
        missing = window * np.maximum(np.maximum(first, second) - arriving - leaving, 0)
        dose = next_dose(dose, missing * loading, np.maximum(np.maximum(first, second), arriving + leaving + missing) * loading, pressure)
    return 1 - np.exp(-dose)


def ends():
    s = Svg(ACROSS, 300, 'Completing the last chord',
            'Left, exposure along the center of a line near its end. The segments alone fall to half at the end point. The completion contact restores the full level up to the edge of the tip. Right, a right-angle corner as pixels, from the segments alone and with the completion contact, which fills the outer corner.')
    pressure, depth = .5, -.12
    s.rect(0, 0, 424, 300)
    left, right, bottom, top = 56, 396, 232, 60
    place = lambda x, value: (left + (x + 2.2) / 3.5 * (right - left), bottom - value * (bottom - top))
    at = np.linspace(-2.2, 1.3, 281)
    level = float(line_exposure(np.float64(0), -1, 1, pressure, depth, CHARCOAL))
    partial = np.array([float(line_exposure(np.float64(0), -50, -x, pressure, depth, CHARCOAL)) for x in at]) / level
    window = np.where(np.abs(at) <= 1, engagement(at * at, pressure, depth, CHARCOAL), 0)
    completed = partial + window * np.maximum(1 - partial, 0)
    body = [place(x, value) for x, value in zip(at, completed)]
    under = [place(x, value) for x, value in zip(at, partial)]
    s.add(f'<path d="{polyline(body)}{polyline(under[::-1]).replace("M", "L")}Z" {paint("warm")}/>')
    s.path(f'M{left} {bottom}H{right}', 'mid')
    s.path(f'M{place(0, 0)[0]:.1f} {bottom}V{top - 12}', 'mid', width=1.5, dash='2 5')
    s.path(polyline(under), 'ink', width=2.5)
    s.path(polyline(body), 'hot', width=2.5)
    s.dot(*place(0, .5), 4.5, 'ink')
    s.text(place(0, 0)[0], top - 22, 'end point', 14, anchor='middle')
    s.math(left - 12, top + 5, '*F*', 15, 'end')
    s.text(left - 12, bottom + 5, '0', 14, anchor='end')
    s.math(place(0, .5)[0] - 14, place(0, .5)[1] + 20, '½ *F*', 15, 'end')
    s.path(f'M{place(0, 0)[0]:.1f} {bottom + 16}V{bottom + 24}H{place(1, 0)[0]:.1f}V{bottom + 16}', 'soft')
    s.text(place(.5, 0)[0], bottom + 44, 'tip radius', 14, anchor='middle')
    s.rect(444, 0, 436, 300)
    cells, pitch, side = 17, 11.2, 9.6
    for index, (name, completed) in enumerate((('segments', False), ('+ completion', True))):
        alphas = corner_doses(cells, 1.75, pressure, depth, CHARCOAL, completed)
        x0, y0 = 464 + index * (cells * pitch + 18), 44
        for row in range(cells):
            for column in range(cells):
                shaded_cell(s, x0 + column * pitch, y0 + row * pitch, side, float(alphas[row, column]), 3)
        s.text(x0 + cells * pitch / 2, y0 + cells * pitch + 32, name, 15, 'ink', 600, 'middle')
    s.save('dry-media-ends.svg')


def pixels():
    s = Svg(ACROSS, 330, 'A pixel projected on the stroke normal',
            'Left, a pixel square partly covered by a stroke. Projected on the stroke normal its area is a trapezoid, clipped to the part the tip touches, with two quadrature nodes. Right, opacity against the covered share of a pixel. Averaging opacity is a straight line. Averaging exposure first gives 0.95 at half cover.')
    s.rect(0, 0, 480, 330)
    angle = math.radians(24)
    normal, along = np.array([math.sin(angle), -math.cos(angle)]), np.array([math.cos(angle), math.sin(angle)])
    center, side = np.array([134, 134]), 150
    big, small = max(abs(normal)), min(abs(normal))
    reach, flat, edge = (big + small) / 2, (big - small) / 2, .12
    corners = [(-.5, -.5), (.5, -.5), (.5, .5), (-.5, .5)]
    s.shape([tuple(center + side * np.array(corner)) for corner in corners], 'well', 14)
    touched = []
    for index, corner in enumerate(corners):
        following = corners[(index + 1) % 4]
        here, there = (float(np.dot(spot, normal)) - edge for spot in (corner, following))
        if here <= 0:
            touched.append(np.array(corner))
        if here * there < 0:
            touched.append(np.array(corner) + here / (here - there) * (np.array(following) - np.array(corner)))
    s.shape([tuple(center + side * spot) for spot in touched], 'warm', 14)
    on_stroke = lambda u, reached: center + side * (normal * u + along * reached)
    s.path(polyline((on_stroke(edge, -.62), on_stroke(edge, .74))), 'hot', width=2.5)
    origin, tall = center + along * side * 1.16, 86
    density = lambda u: 1 / big if abs(u) <= flat else max(0, (reach - abs(u)) / (big * small))
    projected = lambda u, value: origin + normal * u * side + along * value * tall
    s.shape([tuple(projected(u, density(u))) for u in (-reach, -flat, flat, reach)], 'well', 6)
    s.shape([tuple(projected(u, density(u))) for u in (-reach, -flat, edge)] + [tuple(projected(edge, 0))], 'warm', 6)
    s.path(polyline((projected(-reach - .04, 0), projected(reach + .14, 0))), 'soft', width=2, end='ink')
    middle, extent = (edge - reach) / 2, (edge + reach) / 2
    nodes = [middle + sign * extent / math.sqrt(3) for sign in (-1, 1)]
    s.path(polyline([on_stroke(u, 0) for u in nodes]), 'accent', width=1.5, dash='2 5')
    for u in nodes:
        s.path(polyline((projected(u, 0), projected(u, density(u)))), 'accent', width=2)
        s.dot(*projected(u, density(u)), 5, 'accent')
        s.dot(*on_stroke(u, 0), 5, 'accent')
    s.label(134, 42, 'pixel', 'middle')
    tip = projected(reach + .14, 0)
    s.math(tip[0] + 12, tip[1] + 8, '*n*', 17)
    s.text(projected(-.1, 1.2)[0] + 6, projected(-.1, 1.2)[1] + 16, 'density')
    s.rect(500, 0, 380, 330)
    left, right, bottom, top = 552, 848, 262, 54
    place = lambda x, value: (left + x * (right - left), bottom - value * (bottom - top))
    grid = np.linspace(0, 1, 80)
    s.path(f'M{left} {bottom}H{right}', 'mid')
    s.path(polyline([place(x, 1 - math.exp(-6 * x)) for x in grid]), 'soft', width=2.5, dash='2 6')
    s.path(polyline([place(x, x * (1 - math.exp(-6))) for x in grid]), 'accent', width=3)
    s.path(f'M{place(.5, 0)[0]:.1f} {bottom}V{place(0, .95)[1]:.1f}', 'mid', width=1.5, dash='2 5')
    for value in (.95, .5):
        s.dot(*place(.5, value), 4.5, 'accent' if value == .5 else 'soft')
    s.label(place(.5, 0)[0] + 12, place(0, .95)[1] + 24, '0.95')
    s.label(place(.5, 0)[0] + 12, place(0, .5)[1] + 20, '0.50')
    s.text(left - 12, bottom + 5, '0', 14, anchor='end')
    s.text(left - 12, top + 5, '1', 14, anchor='end')
    s.math(left - 12, (top + bottom) / 2 + 5, '*α*', 16, 'end')
    s.text((left + right) / 2, bottom + 38, 'covered share', 14, anchor='middle')
    s.save('dry-media-pixels.svg')


contact()
sweep()
layers()
ends()
pixels()

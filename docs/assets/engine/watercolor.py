import struct

import numpy as np
from kit import Svg, box, paint, rounded

NEIGHBORS = ((0, 1), (1, 0), (0, -1), (-1, 0))
CELLS = np.ones((4, 4))


def smoothstep(low, high, value):
    t = np.clip((value - low) / (high - low), 0, 1)
    return t * t * (3 - 2 * t)


def shifted(field, dy, dx, closed=False):
    padded = np.pad(field, 1, mode='constant' if closed else 'edge')
    return padded[1 + dy:padded.shape[0] - 1 + dy, 1 + dx:padded.shape[1] - 1 + dx]


def bilinear(field, y, x):
    rows, columns = field.shape
    y, x = np.clip(y, 0, rows - 1), np.clip(x, 0, columns - 1)
    top, left = np.minimum(np.floor(y).astype(int), rows - 2), np.minimum(np.floor(x).astype(int), columns - 2)
    down, right = y - top, x - left
    return ((field[top, left] * (1 - right) + field[top, left + 1] * right) * (1 - down)
            + (field[top + 1, left] * (1 - right) + field[top + 1, left + 1] * right) * down)


def gradient(field):
    return (.5 * (shifted(field, 0, 1) - shifted(field, 0, -1)), .5 * (shifted(field, 1, 0) - shifted(field, -1, 0)))


def laplacian(field):
    return sum(shifted(field, *step) for step in NEIGHBORS) - 4 * field


def coarse_flow(film, steps, pushes, rows, columns):
    u, v = np.zeros((rows, columns)), np.zeros((rows, columns))
    y, x = np.mgrid[:rows, :columns].astype(float)
    mobility = min(film / .3, 1) ** 2
    live = smoothstep(0, .1, mobility)
    friction = min(1.5 * film * film, 1)
    reach = 9810 * 2.1 * film / 3600 * friction / (friction + 1 / 60)
    weight = live * reach / (4 * reach + 1.69 ** 2)
    for step in range(steps):
        for center_y, center_x, radius, drag, goal, half in pushes(step):
            dy, dx = y * 5 + 2 - center_y, x * 5 + 2 - center_x
            along = np.clip(dx / max(half, 1e-9), -1, 1) * half
            pull = drag * np.clip((1 - np.hypot(dx - along, dy) / (radius + 2.5)) * 2, 0, 1)
            u, v = u + pull * (goal - u), v - pull * v
        back_y, back_x = y - v / 5, x - u / 5
        slow = np.exp(-1 / max(60 * friction, 1e-3))
        u, v = bilinear(u, back_y, back_x) * slow, bilinear(v, back_y, back_x) * slow
        spin = gradient(v)[0] - gradient(u)[1]
        slope_x, slope_y = gradient(abs(spin))
        curl = .15 * mobility * spin / (np.hypot(slope_x, slope_y) + 1e-6)
        force_x, force_y = curl * slope_y, -curl * slope_x
        cap = np.minimum(1, .6 / np.maximum(np.hypot(force_x, force_y), 1e-9))
        u, v = (u + force_x * cap) * live, (v + force_y * cap) * live
        u, v = (u + .05 * laplacian(u)) * live, (v + .05 * laplacian(v)) * live
        spread = .5 * (shifted(u, 0, 1, True) - shifted(u, 0, -1, True) + shifted(v, 1, 0, True) - shifted(v, -1, 0, True))
        pressure = np.zeros_like(u)
        for _ in range(12):
            pressure = (sum(shifted(pressure, *side) for side in NEIGHBORS) - spread) * weight
        push_x, push_y = gradient(pressure)
        u, v = (u - push_x) * live, (v - push_y) * live
    return u, v


def paper(cells, seed, spread=.17):
    noise = np.random.default_rng(seed).standard_normal((cells * 4, cells * 4))
    frequency = np.hypot(*np.meshgrid(np.fft.fftfreq(cells * 4), np.fft.fftfreq(cells * 4)))
    grain = np.fft.ifft2(np.fft.fft2(noise) * np.exp(-(frequency / .09) ** 2)).real
    pixels = np.clip(.5 + .12 / .17 * grain / grain.std() * spread, 0, 1)
    return pixels.reshape(cells, 4, cells, 4).mean((1, 3)), pixels


def toward(field, direction):
    dy, dx = NEIGHBORS[direction]
    return np.roll(field, (-dy, -dx), (0, 1))


class Wash:
    def __init__(self, seed, cells=32):
        self.height, self.pixels = paper(cells, seed)
        self.capacity = .7 + .6 * (1 - self.height)
        self.ticks = 0

    def lay(self, touched, water, pigment):
        self.touched, self.covered = touched, touched.copy()
        share = self.share(touched)
        self.water, self.pigment = water * share, water * share * pigment
        self.deposit, self.peak = np.zeros_like(share), np.minimum(self.water / self.capacity, 2)
        self.moving = np.repeat((self.water / 6)[None], 4, 0)

    def share(self, mask):
        cells = len(self.height)
        return mask.reshape(cells, 4, cells, 4).mean((1, 3))

    def afloat(self):
        return smoothstep(.6, 1, self.water / self.capacity)

    def step(self):
        water, height = self.water, self.height
        wet = water > .03
        film = np.maximum(water - self.capacity, 0)
        bounce = .99 - (.99 - .1 * (1.3 - .6 * height)) * np.clip(film / .3, 0, 1)
        delay = 1 + 1.5 * (1 - np.clip(film / .3, 0, 1) ** 2)
        sides = sum(toward(wet.astype(float), d) for d in range(4))
        corners = sum(np.roll(wet.astype(float), (a, b), (0, 1)) for a in (-1, 1) for b in (-1, 1))
        pin = .7 * (.4 + 1.2 * height) * (1.6 - .3 * (sides + .7 * corners) * 4 / 6.8)
        gate = self.share(self.covered) >= .25
        density = self.pigment * self.afloat() / np.maximum(water, 1e-6)
        rest = np.maximum(water - self.moving.sum(0), 0)
        arriving, leaving = np.zeros_like(self.moving), np.zeros_like(self.moving)
        for d in range(4):
            other_wet, other_film, other_density = toward(wet, d), toward(film, d), toward(density, d)
            own, incoming = self.moving[d], toward(self.moving[(d + 2) % 4], d)
            wall = .5 * (bounce + toward(bounce, d))
            passing = (1 - wall) * np.clip((.5 * (film + other_film) / .45) ** 3, .015, 1)
            out, back = np.where(other_wet, passing * own, 0), np.where(other_wet, wall * own, own)
            rest += np.where(other_wet, (1 - wall - passing) * own, 0)
            enters = np.where(wet, passing * incoming, 0)
            tilt = .2 * (height - toward(height, d))
            floods = wet & ~other_wet & (film + tilt > toward(pin, d))
            flooded = ~wet & other_wet & (other_film - tilt > pin)
            out, back = np.where(floods, .5 * own, out), np.where(floods, .5 * own, back)
            enters = np.where(flooded, .5 * incoming, enters)
            arriving[(d + 2) % 4] = enters + back
            net = out - enters
            carried = np.where(net > 0, net / delay * density, net / toward(delay, d) * other_density)
            shallow = np.minimum(film, other_film)
            mixing = .005 * np.minimum(shallow, .8) + .5 * abs(net) + .02 * np.minimum(shallow / .3, 1) ** 3 / (1 + 3 * (density + other_density))
            carried += np.where(wet & other_wet, np.minimum(mixing, .2 * np.minimum(water, toward(water, d))) * (density - other_density), 0)
            leaving[d] = np.where(gate & toward(gate, d), np.maximum(carried, 0), 0)
        leaving *= np.minimum(1, .9 * self.pigment / np.maximum(leaving.sum(0), 1e-30))
        total = rest + arriving.sum(0)
        flow = np.stack((arriving[0] - arriving[2], arriving[1] - arriving[3])) / np.maximum(total, 1e-6)
        flow *= np.minimum(1, .3 / np.maximum(np.hypot(*flow), 1e-9))
        balance = total / 6 * (1 + 3 * np.stack((flow[0], flow[1], -flow[0], -flow[1])))
        change, still = balance - arriving, total - balance.sum(0) - rest
        energy = .35 * (change.sum(0) - 4 * still) * .05
        moving = np.maximum(arriving + 1.25 * change + energy, 0)
        rest = np.maximum(rest + 1.25 * still - 4 * energy, 0)
        moving *= total / np.maximum(rest + moving.sum(0), 1e-9)
        self.water = np.maximum(total - .075 / 60 * (1 + .6 * np.where(total > .03, (4 - sides) / 4, 0)), 0)
        self.moving = moving * self.water / np.maximum(total, 1e-30)
        pigment = self.pigment - leaving.sum(0) + sum(toward(leaving[(d + 2) % 4], d) for d in range(4))
        lifted = self.deposit * .00798 * np.clip(np.maximum(self.water - self.capacity, 0) / .6, 0, 1)
        dry = self.water < .05
        self.deposit = self.deposit - lifted + np.where(dry, pigment + lifted, 0)
        self.pigment = np.where(dry, 0, pigment + lifted)
        self.peak = np.maximum(self.peak, np.minimum(self.water / self.capacity, 2))
        if self.ticks % 4 == 0:
            self.grow()
        self.ticks += 1

    def grow(self):
        cells = len(self.height)
        offset, far = np.tile(abs(2 * np.arange(4) - 3) / 8, cells), np.tile(np.arange(4) >= 2, cells)
        here, east, south, west, north = (np.kron(f, CELLS) for f in (self.water, *(toward(self.water, d) for d in range(4))))
        nearby = here + offset[None] * (np.where(far[None], east, west) - here) + offset[:, None] * (np.where(far[:, None], south, north) - here)
        self.covered |= nearby / (.21 * np.kron(self.capacity, CELLS)) + .5 * (self.pixels - .5) > 1

    def cover(self):
        extent = np.clip(1.4 * np.maximum(self.peak, np.minimum(self.water / self.capacity, 2)), 0, 1)

        def blurred(weights):
            half, field = len(weights) // 2, extent
            for axis in (0, 1):
                field = sum(w * np.roll(field, k - half, axis) for k, w in enumerate(weights)) / sum(weights)
            return field
        return np.maximum(blurred((1, 8, 28, 56, 70, 56, 28, 8, 1)), .9 * blurred((1, 2, 1)))

    def bake(self):
        cover, share, afloat = self.cover(), self.share(self.touched), self.afloat()
        wetness = np.clip(np.maximum(self.peak, self.water / self.capacity), 0, 1)
        scale = np.where(share > 0, 1 / np.maximum(share + (1 - share) * smoothstep(.42, .58, cover), 1e-6), 1)
        settled = (self.deposit + self.pigment * (1 - afloat)) * wetness * scale
        floating = self.pigment * afloat * (1 + .3 * np.clip(self.water / self.capacity, 0, 1)) * wetness * scale
        y, x = np.mgrid[:self.pixels.shape[0], :self.pixels.shape[1]] / 4 - .375
        settled, floating, norm, height, cover = (bilinear(f, y, x) for f in (settled, floating, wetness, self.height, cover))
        grain = (1 + .64 * (.5 - self.pixels)) / (1 + .64 * (.5 - height))
        density = (settled * grain + floating) / np.maximum(norm, 1e-3)
        bulk = smoothstep(.42, .58, cover + .35 * (self.pixels - .5)) * self.covered
        return np.maximum(self.touched, bulk) * (1 - np.exp(-density))


def small_arrow(center_x, center_y, dx, dy, length):
    unit = np.array((dx, dy)) / np.hypot(dx, dy)
    side = np.array((-unit[1], unit[0]))
    start, tip = np.array((center_x, center_y)) - unit * length / 2, np.array((center_x, center_y)) + unit * length / 2
    left, right = tip - unit * 3.6 + side * 3.2, tip - unit * 3.6 - side * 3.2
    points = ' '.join(f'{x:.1f} {y:.1f}' for x, y in (left, tip, right))
    return f'M{start[0]:.1f} {start[1]:.1f}L{tip[0]:.1f} {tip[1]:.1f}M{points[:points.index(" ", points.index(" ") + 1)]}L{" ".join(points.split()[2:])}'


def draw_flow():
    s = Svg(880, 280, 'One push at three depths', 'Water velocity on the 20 px grid at film depths 0.1, 0.3 and 1. '
            'During the push the thin film moves only under the brush, while deeper water also moves around it. '
            'A tenth of a second later the thin film is still, the middle one is slowing and the deep one is still moving.')
    speed = 600 / 4 / 240

    def pushes(step):
        for sample in range(4 if step < 10 else 0):
            yield 42, 62 - (40 - step * 4 - sample) * speed, 9, .5, 2.8 * speed, speed / 2
    for row, name in enumerate(('Push', '+0.1 s')):
        s.label(0, 48 + 55 + row * 116, name)
    for column, (film, tint) in enumerate(((.1, .3), (.3, .6), (1, 1))):
        left = 88 + column * 272
        s.rect(left, 0, 248, 280)
        s.math(left + 14, 32, f'*h* = {film:g}')
        for row, steps in enumerate((10, 16)):
            u, v = coarse_flow(film, steps, pushes, 17, 25)
            top = 48 + row * 116
            for y in range(5):
                for x in range(11):
                    s.add(f'<rect x="{left + 15 + x * 20}" y="{top + y * 20 + 1}" width="18" height="18" rx="5" fill-opacity="{tint}" {paint("select")}/>')
            arrows = []
            for y in range(5):
                for x in range(11):
                    dx, dy = u[y + 6, x + 7], v[y + 6, x + 7]
                    size = np.hypot(dx, dy)
                    if size > .08:
                        arrows.append(small_arrow(left + 24 + x * 20, top + 10 + y * 20, dx, dy, 4 + 8 * min(size, 1.5) / 1.1))
            if arrows:
                s.path(''.join(arrows), 'accent', width=1.7)
            if row == 0:
                center = left + 24 + 5 * 20, top + 10 + 2 * 20
                s.add(f'<circle cx="{center[0]:.1f}" cy="{center[1]:.1f}" r="36" stroke-width="3" {paint("none", "hot")}/>')
    s.save('watercolor-flow.svg')


def transported(steps, move, corrected):
    cells = np.arange(64)
    field = ((cells >= 8) & (cells < 22)).astype(float)

    def sample(values, position):
        low = np.clip(np.floor(position).astype(int), 0, 62)
        return values[low] + (values[low + 1] - values[low]) * np.clip(position - low, 0, 1)
    for _ in range(steps):
        forward = sample(field, cells - move)
        if corrected:
            low = np.clip(np.floor(cells - move).astype(int), 0, 62)
            pair = np.stack((field[low], field[low + 1]))
            field = np.clip(forward + .5 * (field - sample(forward, cells + move)), pair.min(0), pair.max(0))
        else:
            field = forward
    return field


def draw_carry():
    s = Svg(880, 264, 'Pigment advection', 'Left: a cell traces the flow back to a point between four donor cells, then traces the result the other way to estimate the error. '
            'Right: a band of pigment after 60 steps. Plain semi-Lagrangian transport has smeared it, the limited MacCormack step keeps its edges.')
    s.rect(0, 0, 320, 264)
    size, left, top = 41, 16.5, 20
    for y in range(4):
        for x in range(7):
            tone = 'select' if x in (1, 2) and y in (1, 2) else 'warm' if x in (4, 5) and y in (0, 1) else 'well'
            s.rect(left + x * size + 2, top + y * size + 2, size - 4, size - 4, tone, 9)
    here, before, after = ((left + x * size, top + y * size) for x, y in ((3.5, 1.5), (2.05, 1.85), (4.95, 1.15)))
    for point, tone, name, lift in ((before, 'accent', '*f*', 24), (after, 'hot', '*r*', -14)):
        s.dot(*point, 5, tone)
        dx, dy = point[0] - here[0], point[1] - here[1]
        s.arrow(f'M{here[0] + dx * .16:.1f} {here[1] + dy * .16:.1f}L{here[0] + dx * .86:.1f} {here[1] + dy * .86:.1f}', tone)
        s.math(point[0], point[1] + lift, name, 16, 'middle')
    s.dot(*here, 5, 'ink')
    s.math(here[0], here[1] - 14, '*c*', 16, 'middle')
    s.math(160, 230, "*c*′ = *c* + (*f* − *c*) + ½ (*c* − *r*)", 16, 'middle')
    s.rect(336, 0, 544, 264)
    plot_left, plot_right, base, tall = 360, 856, 216, 150

    def curve(values):
        shown = range(18, 57)
        return 'M' + 'L'.join(f'{plot_left + (x - 18) / 38 * (plot_right - plot_left):.1f} {base - values[x] * tall:.1f}' for x in shown)

    plain, sharp = transported(60, .37, False), transported(60, .37, True)
    scale = (plot_right - plot_left) / 38
    exact_left = plot_left + (8 + 60 * .37 - .5 - 18) * scale
    s.rect(exact_left, base - tall, 14 * scale, tall, 'well', 9)
    s.path(f'M{plot_left} {base}H{plot_right}', 'mid')
    s.path(curve(plain), 'soft', width=2.5)
    s.path(curve(sharp), 'hot', width=3)
    s.label(plot_left, 40, 'After 60 steps')
    s.text(plot_right, 40, 'MacCormack', 15, 'hot', 600, 'end')
    s.text(plot_right, 62, 'semi-Lagrangian', 15, 'soft', 600, 'end')
    s.path(f'M{plot_left} 242H{plot_left + 4 * scale:.1f}', 'mid', width=3)
    s.text(plot_left + 4 * scale + 10, 247, '4 cells')
    s.save('watercolor-carry.svg')


def draw_paper():
    s = Svg(880, 280, 'Water in the paper', 'Left: a slice through a wash. Each cell of paper holds water up to its capacity, less on high paper, and only the film above that can flow. '
            'Right: the share of water leaving a cell that crosses the face, loses its speed or bounces back, against film depth.')
    s.rect(0, 0, 472, 280)
    wash = Wash(8, 32)
    pixels = np.mgrid[:128, :128]
    wash.lay(np.hypot(pixels[0] - 63.5, pixels[1] - 63.5) < 26, 1.5, .5)
    for _ in range(40):
        wash.step()
    base, unit, width = 256, 118, 25
    for index in range(15):
        row, column = 16, 8 + index
        x = 20 + index * width
        paper_top = 14 + .6 * wash.height[row, column] * unit
        held = min(wash.water[row, column], wash.capacity[row, column]) * unit
        film = max(wash.water[row, column] - wash.capacity[row, column], 0) * unit
        s.rect(x, base - paper_top, width - 4, paper_top, 'mid', 6)
        if index == 7:
            for name, height in (('paper', paper_top / 2), ('held', paper_top + held / 2), ('film', paper_top + held + film / 2)):
                s.label(408, base - height + 5, name)
        if held > 2:
            s.rect(x, base - paper_top - held - 2, width - 4, held, 'select', 6)
        if film > 2:
            s.rect(x, base - paper_top - held - film - 4, width - 4, film, 'accent', 6)
    s.rect(488, 0, 392, 280)
    left, right, low, tall = 512, 856, 228, 192
    film = np.linspace(0, .6, 61)
    wall = .99 - .89 * np.clip(film / .3, 0, 1)
    passes = (1 - wall) * np.clip((film / .45) ** 3, .015, 1)

    def band(lower, upper, tone):
        across = left + film / .6 * (right - left)
        edge = [f'{x:.1f} {low - y * tall:.1f}' for x, y in zip(across, upper)] + [f'{x:.1f} {low - y * tall:.1f}' for x, y in zip(across[::-1], lower[::-1])]
        s.path('M' + 'L'.join(edge) + 'Z', tone, tone, 1)
    s.defs.append(f'<clipPath id="shares"><path d="{rounded(box(left, low - tall, right - left, tall), 9)}"/></clipPath>')
    s.add('<g clip-path="url(#shares)">')
    band(np.zeros(61), passes, 'accent')
    band(passes, 1 - wall, 'select')
    band(1 - wall, np.ones(61), 'mid')
    s.add('</g>')
    s.text(left + 18, low - tall + 30, 'bounces', 15, 'ink', 600)
    s.text(left + 132, low - tall * .46, 'slows', 15, 'ink', 600)
    s.text(right - 18, low - 24, 'passes', 15, 'on', 600, 'end')
    s.text(left, 256, '0')
    s.text(right, 256, '0.6', anchor='end')
    s.text((left + right) / 2, 256, 'film', anchor='middle')
    s.save('watercolor-paper.svg')


def squares(s, mask, left, top, pitch, solid, tone, opacity=1):
    radius = .27 * solid
    inner = solid - 2 * radius
    outline = ''.join(f'M{left + x * pitch + radius:g} {top + y * pitch + radius:g}h{inner:g}v{inner:g}h-{inner:g}z' for y, x in zip(*np.nonzero(mask)))
    s.path(outline, tone, tone, 2 * radius, opacity=opacity)


def tinted(s, values, left, top, pitch, solid, levels=12):
    steps = np.round(np.clip(values, 0, 1) * levels).astype(int)
    for level in range(1, levels + 1):
        if (steps == level).any():
            squares(s, steps == level, left, top, pitch, solid, 'hot', round(level / levels, 3))


def baked_pixels(s, values, left, top, pitch, levels=32):
    steps = np.round(np.clip(values, 0, 1) * levels).astype(int)
    for level in range(1, levels + 1):
        if (steps == level).any():
            d = ''.join(f'M{left + x * pitch} {top + y * pitch}h{pitch}v{pitch}h-{pitch}z' for y, x in zip(*np.nonzero(steps == level)))
            s.add(f'<path d="{d}" fill-opacity="{level / levels:.3f}" {paint("hot")}/>')


def draw_pixels():
    s = Svg(880, 230, 'Pixels from cells', 'Left: pigment stored on 4 px cells. Middle: the 16 pixels of each cell the brush touched, and those the water reached later. '
            'Right: the layer pixels, with the density of the cells inside the shape of the mask.')
    wash = Wash(2, 16)
    y, x = np.mgrid[:64, :64] + .5
    t = np.linspace(0, 1, 400)
    path_x, path_y = 11 + 34 * t, 42.5 - 16 * t - 5 * np.sin(np.pi * t)
    width = .7 + 6.2 * np.clip(t - .18, 0, 1) ** .9
    distance = np.hypot(x[..., None] - path_x, y[..., None] - path_y) - width
    wash.lay(distance.min(-1) < 0, 1.55, .62)
    for _ in range(12):
        wash.step()
    rows, columns = slice(4, 11), slice(2, 13)
    fine_rows, fine_columns = slice(16, 44), slice(8, 52)
    baked = wash.bake()[fine_rows, fine_columns]
    cells = 1 - np.exp(-wash.pigment - wash.deposit)[rows, columns]
    for index, name in enumerate(('Cells', 'Mask', 'Layer')):
        left = index * 299
        s.rect(left, 0, 282, 230)
        s.label(left + 141, 212, name, 'middle')
        if index < 2:
            squares(s, np.ones((7, 11), bool), left + 10, 14, 24, 22, 'well')
    tinted(s, cells, 10, 14, 24, 22)
    touched, covered = wash.touched[fine_rows, fine_columns], wash.covered[fine_rows, fine_columns]
    squares(s, covered & ~touched, 309, 14, 6, 5, 'warm')
    squares(s, touched, 309, 14, 6, 5, 'hot')
    s.rect(608, 14, 264, 168, 'paper', 9)
    baked_pixels(s, baked, 608, 14, 6)
    s.save('watercolor-pixels.svg')


def draw_sum():
    s = Svg(880, 236, 'Exact sums', 'Three floating point amounts drop their 24-bit mantissas into a register of ten 32-bit words at the place their exponents give. '
            'Carries move to the next word, so the total does not depend on the order of the threads.')
    s.rect(0, 0, 880, 236)
    amounts = (12.3, .0427, 2.6e-7)
    bit_width, word_width, word_gap, right = 2.3, 73.6, 4, 860

    def place(bit):
        return right - (bit // 32) * (word_width + word_gap) - (bit % 32 + 1) * bit_width

    def bits(value, shift, top, height, tone, count):
        lit = [bit for bit in range(count) if value >> bit & 1]
        s.path(''.join(f'M{place(bit + shift) + bit_width / 2:.2f} {top}v{height}' for bit in lit), tone, width=1.5)

    total = 0
    for index, amount in enumerate(amounts):
        raw = struct.unpack('<I', struct.pack('<f', amount))[0]
        shift, mantissa = (raw >> 23) - 1, raw & 0x7fffff | 0x800000
        total += mantissa << shift
        top = 22 + index * 38
        low, high = place(shift) + bit_width, place(shift + 23)
        s.rect(high - 3, top - 3, low - high + 6, 28, 'warm', 6)
        bits(mantissa, shift, top + 1, 20, 'hot', 24)
        s.math(20, top + 17, ('12.3', '0.0427', '2.6 × 10⁻⁷')[index])
    for word in range(10):
        x = right - word * (word_width + word_gap) - word_width
        s.rect(x, 144, word_width, 48, 'select' if total >> 32 * word & 0xffffffff else 'well', 9)
        s.text(x + word_width / 2, 216, str(word), 14, 'soft', 400, 'middle')
    bits(total, 0, 154, 28, 'accent', 320)
    s.save('watercolor-sum.svg')


for draw in (draw_flow, draw_carry, draw_paper, draw_pixels, draw_sum):
    draw()

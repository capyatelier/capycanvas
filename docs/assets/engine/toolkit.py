import bisect
import math

import numpy as np

from kit import Svg, box, paint, rounded

REFRESH_NS = 8_333_333


def polyline(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def build():
    s = Svg(880, 300, 'Rebuilding a scene', 'State values feed five components. One value changed, so the one component that read it runs again and replaces its own range of drawing commands. The other ranges are copied.')
    s.rect(0, 0, 880, 300)
    left, right = 150, 856
    s.label(24, 47, 'State')
    s.label(24, 149, 'Components')
    s.label(24, 257, 'Commands')
    cells, cell_width = 12, 40
    step = (right - left - cell_width) / (cells - 1)
    centers = [left + index * step + cell_width / 2 for index in range(cells)]
    changed_value, changed_component = 6, 2
    for index, center in enumerate(centers):
        s.rect(center - cell_width / 2, 28, cell_width, 28, 'hot' if index == changed_value else 'pale', 8)
    counts, reads = (9, 7, 11, 6, 10), ((0, 1, 3), (2, 4), (5, 6), (8,), (7, 9, 11))
    pitch = 15
    gap = (right - left - sum(count * pitch - 3 for count in counts)) / (len(counts) - 1)
    x = left
    for component, (count, values) in enumerate(zip(counts, reads)):
        width = count * pitch - 3
        hot = component == changed_component
        middle = x + width / 2
        for order, value in enumerate(values):
            port = middle + (order - (len(values) - 1) / 2) * 22
            live = hot and value == changed_value
            s.path(f'M{centers[value]:.1f} 60C{centers[value]:.1f} 92 {port:.1f} 84 {port:.1f} 120', 'hot' if live else 'mid', width=2.5 if live else 1.75,
                   end='hot' if live else None)
        s.rect(x, 124, width, 40, 'warm' if hot else 'well', 11, 'hot' if hot else 'none', 2)
        if hot:
            s.arrow(f'M{middle:.1f} 172V226', 'hot')
        else:
            s.path(f'M{middle:.1f} 174V228', 'mid', width=1.75, dash='2 6')
        for command in range(count):
            s.rect(x + command * pitch, 238, 12, 32, 'hot' if hot else 'pale', 4)
        x += width + gap
    s.save('toolkit-build.svg')


def fling_table():
    def cubic(a, b, t):
        return 3 * t * (1 - t) * ((1 - t) * a + t * b) + t**3
    table = [0.0]
    for index in range(1, 100):
        low, high = 0.0, 1.0
        for _ in range(64):
            middle = (low + high) / 2
            low, high = (middle, high) if cubic(.175, .35, middle) < index / 100 else (low, middle)
        table.append(cubic(.5, 1.0, (low + high) / 2))
    return table + [1.0]


def fling_into_edge(velocity, edge):
    table = fling_table()
    friction = .015 * 9.80665 * 39.37 * 160 * .84
    rate = math.log(.78) / math.log(.9)
    decay = math.log(.35 * velocity / friction) / (rate - 1)
    duration, distance = math.exp(decay), friction * math.exp(rate * decay)

    def at(progress):
        index = min(int(progress * 100), 99)
        slope = table[index + 1] - table[index]
        return table[index] + (progress * 100 - index) * slope, slope * 100

    fraction = edge / distance
    index = bisect.bisect_right(table, fraction) - 1
    arrival = (index + (fraction - table[index]) / (table[index + 1] - table[index])) / 100
    carried = distance / duration * at(arrival)[1]
    omega = math.sqrt(500 / .5)

    def position(seconds):
        if seconds >= arrival * duration:
            elapsed = seconds - arrival * duration
            return edge + carried * elapsed * math.exp(-omega * elapsed)
        return distance * at(seconds / duration)[0]
    return position, arrival * duration


def motion():
    s = Svg(880, 316, 'Scrolling while layout is busy', 'A fling runs to the end of a list, overshoots and springs back. The compositor samples the curve at every refresh while one long layout runs.')
    s.rect(0, 0, 880, 316)
    left, right, top, bottom = 150, 850, 34, 196
    edge = 150
    position, arrival = fling_into_edge(1900, edge)
    span = 42 * REFRESH_NS * 1e-9
    peak = max(position(span * index / 2000) for index in range(2001))
    to_x = lambda seconds: left + (right - left) * seconds / span
    to_y = lambda offset: bottom - (bottom - top) * offset / peak
    s.label(24, 60, 'Offset')
    s.path(f'M{left} {to_y(edge):.1f}H{right}', 'mid', width=1.75, dash='2 6')
    s.text(left, to_y(edge) - 8, 'end of list', 14, 'soft')
    s.path(polyline([(to_x(span * index / 400), to_y(position(span * index / 400))) for index in range(401)]), 'accent', width=2.5)
    for frame in range(43):
        seconds = frame * REFRESH_NS * 1e-9
        s.dot(to_x(seconds), to_y(position(seconds)), 4, 'accent')
        s.rect(to_x(seconds) - 4, 226, 8, 24, 'accent', 3)
    s.label(24, 243, 'Compositor')
    s.label(24, 285, 'Layout')
    for start, end in ((0, 1.6), (5, 24), (28, 30), (35, 36.5)):
        s.rect(to_x(start * REFRESH_NS * 1e-9) - 4, 268, (right - left) * (end - start) / 42 + 8, 24, 'mid', 7)
    s.save('toolkit-motion.svg')


class LatchPacer:
    def __init__(self, period):
        self.period, self.lead, self.good, self.misses, self.render, self.wake = period, 2_000_000, 0, 0, 0, 0

    def effective_lead(self):
        cushion = self.render + self.wake + 1_000_000
        return min(max(max(self.lead, cushion), 1_500_000), self.period * 3 // 4)

    def observe(self, render, wake, missed):
        self.wake = max(wake, self.wake - self.wake // 16 - 1)
        self.render = max(render, self.render - self.render // 16 - 1)
        step = max(self.period // 32, 200_000)
        self.misses = (self.misses << 1 | missed) & 255
        if self.misses.bit_count() >= 2:
            self.lead, self.good, self.misses = min(self.lead + 2 * step, self.period * 3 // 4), 0, 0
        elif missed:
            self.good = 0
        else:
            self.good += 1
            if self.good >= 48:
                self.lead, self.good, self.misses = max(self.lead - step, 1_500_000), 0, 0


def latch():
    s = Svg(880, 380, 'Latching late', 'A scene waits until a lead time before the refresh, then is drawn. Below, the lead follows the slowest recent frames and decays.')
    s.rect(0, 0, 880, 140)
    marks = (150, 503, 856)
    s.label(24, 77, 'One frame')
    for x in marks:
        s.path(f'M{x} 40V108', 'mid', width=2)
    for x in marks[:2]:
        s.text(x, 28, 'refresh', 14, 'soft', anchor='middle')
    ready, start = 210, 370
    s.dot(ready, 72, 7, 'hot')
    s.text(ready, 104, 'scene', 14, 'soft', anchor='middle')
    s.path(f'M{ready + 14} 72H{start - 12}', 'soft', width=2, dash='1 7', end='ink')
    s.rect(start, 60, 88, 24, 'accent', 8)
    s.path(f'M{start} 102H{marks[1] - 4}', 'soft', width=1.75)
    s.path(f'M{start} 97V107', 'soft', width=1.75)
    s.text((start + marks[1]) / 2, 122, 'lead', 14, 'ink', 600, 'middle')
    s.rect(marks[1] + 8, 60, marks[2] - marks[1] - 16, 24, 'select', 8)
    s.text((marks[1] + marks[2]) / 2, 77, 'on screen', 14, 'ink', 600, 'middle')

    s.rect(0, 160, 880, 220)
    left, right, base, scale = 150, 856, 352, 26
    s.label(24, 196, 'Lead')
    s.label(24, 346, 'Draw time')
    generator = np.random.default_rng(7)
    frames = 88
    draw_times = 900_000 + generator.integers(0, 450_000, frames)
    for frame, slow in ((14, 3_600_000), (44, 2_900_000), (48, 4_900_000)):
        draw_times[frame] = slow
    pacer, step = LatchPacer(REFRESH_NS), (right - left) / frames
    line = []
    for frame, draw in enumerate(int(value) for value in draw_times):
        lead = pacer.effective_lead()
        wake = 80_000
        missed = draw + wake > lead
        x, height = left + frame * step, draw * 1e-6 * scale
        s.rect(x + 1, base - height, step - 2, height, 'hot' if missed else 'pale', 2.5)
        y = base - lead * 1e-6 * scale
        line += [(x, y), (x + step, y)]
        pacer.observe(draw, wake, int(missed))
    s.path(polyline(line), 'accent', width=2.5)
    s.save('toolkit-latch.svg')


CELL = 16


def aligned(x, y, w, h, spread=1.5):
    x0, y0 = (x - spread) // CELL * CELL, (y - spread) // CELL * CELL
    x1, y1 = -(-(x + w + spread) // CELL) * CELL, -(-(y + h + spread) // CELL) * CELL
    return x0, y0, x1 - x0, y1 - y0


def damage():
    s = Svg(880, 272, 'Narrowing damage', 'A changed component marks its whole area. Comparing its drawing commands keeps one row. An image that is two frames old also needs the row changed in the frame before.')
    card, gap, inset = 280, 20, 20
    rows = [(76, 24 + index * 28, 132, 12) for index in range(5)]
    panel = (56, 8, 168, 146)
    current, previous = 3, 1
    fills = (.7, .45, .85, .6, .3)
    titles = ('Component', 'Commands', 'Image age 2')
    for index, title in enumerate(titles):
        x = index * (card + gap)
        s.rect(x, 0, card, 272)
        s.head(x + inset, 34, title)
        origin_x, origin_y = x + inset, 54
        s.rect(origin_x, origin_y, 240, 160, 'well', 10)
        s.rect(origin_x + panel[0], origin_y + panel[1], panel[2], panel[3], 'card', 14)
        for column in range(1, 15):
            s.path(f'M{origin_x + column * CELL} {origin_y + 2}V{origin_y + 158}', 'frame', width=1.25)
        for row in range(1, 10):
            s.path(f'M{origin_x + 2} {origin_y + row * CELL}H{origin_x + 238}', 'frame', width=1.25)
        regions = ([(panel, 'warm')], [(aligned(*rows[current]), 'warm')], [(aligned(*rows[previous]), 'select'), (aligned(*rows[current]), 'warm')])[index]
        for (rx, ry, rw, rh), tone in regions:
            s.rect(origin_x + rx, origin_y + ry, rw, rh, tone, 14 if index == 0 else 5)
        for order, (rx, ry, rw, rh) in enumerate(rows):
            live = order == current
            before = index == 2 and order == previous
            s.rect(origin_x + rx, origin_y + ry, rw, rh, 'pale', 6)
            s.rect(origin_x + rx, origin_y + ry, rw * fills[order], rh, 'hot' if live else 'accent' if before else 'mid', 6)
    s.text(inset, 246, 'area it painted', 14, 'soft')
    s.text(card + gap + inset, 246, 'what differs', 14, 'soft')
    s.math(2 * (card + gap) + inset, 246, '*D*_{n} ∪ *D*_{n−1}')
    s.save('toolkit-damage.svg')


def coverage(center_x, center_y, columns, rows, samples=16):
    offsets = (np.arange(samples) + .5) / samples
    xs = (np.arange(columns)[:, None] + offsets).ravel()
    ys = (np.arange(rows)[:, None] + offsets).ravel()
    dx, dy = np.meshgrid(xs - center_x, ys - center_y)
    outer = (dx / 4.3)**2 + (dy / 5.0)**2 <= 1
    inner = (dx / 2.55)**2 + (dy / 3.75)**2 < 1
    inside = (outer & ~inner).astype(float)
    return inside.reshape(rows, samples, columns, samples).mean(axis=(1, 3))


def text():
    s = Svg(880, 252, 'One glyph at four phases', 'The same ring rasterized at four quarter-pixel positions. The gray of each pixel is the area of the ring inside it.')
    s.rect(0, 0, 880, 252)
    columns, rows, cell, top = 12, 12, 15, 24
    gap = (880 - 2 * 32 - 4 * columns * cell) / 3
    s.defs.append(f'<path id="pixel" d="{rounded(box(.75, .75, cell - 1.5, cell - 1.5), 3.5)}"/>')
    for quarter in range(4):
        x = 32 + quarter * (columns * cell + gap)
        center_x, center_y = 5.6 + quarter / 4, 6.0
        mask = coverage(center_x, center_y, columns, rows)
        for row in range(rows):
            for column in range(columns):
                place = f'<use href="#pixel" x="{x + column * cell:.4g}" y="{top + row * cell}"'
                s.add(f'{place} {paint("well")}/>')
                if mask[row, column] > .004:
                    s.add(f'{place} {paint("ink")} fill-opacity="{mask[row, column]:.3f}"/>')
        for rx, ry in ((4.3, 5.0), (2.55, 3.75)):
            points = [(x + (center_x + rx * math.cos(angle)) * cell, top + (center_y + ry * math.sin(angle)) * cell) for angle in np.linspace(0, 2 * math.pi, 73)]
            s.path(polyline(points) + 'Z', 'accent', width=1.75)
        s.text(x + columns * cell / 2, 234, ('0 px', '¼ px', '½ px', '¾ px')[quarter], 15, 'ink', 600, 'middle')
    s.save('toolkit-text.svg')


build()
motion()
latch()
damage()
text()

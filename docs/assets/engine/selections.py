import math
from collections import defaultdict, deque

import numpy as np

from kit import Svg, box, paint, rounded

FOUR = ((1, 0), (-1, 0), (0, 1), (0, -1))


def component(open_pixels, seed):
    found, queue = np.zeros_like(open_pixels), deque([seed])
    found[seed] = True
    while queue:
        y, x = queue.popleft()
        for dx, dy in FOUR:
            at = y + dy, x + dx
            if 0 <= at[0] < open_pixels.shape[0] and 0 <= at[1] < open_pixels.shape[1] and open_pixels[at] and not found[at]:
                found[at] = True
                queue.append(at)
    return found


def cells(s, name, size, radius, groups):
    s.add(f'<defs><path id="{name}" d="{rounded(box(0, 0, size, size), radius)}"/></defs>')
    for (tone, opacity), places in sorted(groups.items()):
        faint = f' fill-opacity="{opacity:g}"' if opacity < 1 else ''
        s.add(f'<g {paint(tone)}{faint}>' + ''.join(f'<use href="#{name}" x="{x:g}" y="{y:g}"/>' for x, y in places) + '</g>')


def shaded(groups, tone, values, x, y, pitch, levels=10):
    for (row, column), value in np.ndenumerate(values):
        level = round(float(np.clip(value, 0, 1)) * levels) / levels
        if level > 0:
            groups[tone, level].append((round(x + column * pitch, 1), round(y + row * pitch, 1)))


def pixels(s, panel, tone, values, x, y, pitch, levels=10):
    quantized = np.round(np.clip(values, 0, 1) * levels).astype(int)
    for level in range(1, levels + 1):
        runs = []
        for row, line in enumerate(quantized):
            starts = [column for column in range(len(line)) if line[column] == level and (column == 0 or line[column - 1] != level)]
            for start in starts:
                stop = start
                while stop < len(line) and line[stop] == level:
                    stop += 1
                runs.append(f'M{x + start * pitch:g} {y + row * pitch:g}h{(stop - start) * pitch:g}v{pitch:g}h{(start - stop) * pitch:g}z')
        if runs:
            faint = f' fill-opacity="{level / levels:g}"' if level < levels else ''
            s.add(f'<path d="{"".join(runs)}" {paint(tone)}{faint} shape-rendering="crispEdges" clip-path="url(#panel-{panel})"/>')


def labels():
    window, pitch, seam, across, down = 12, 10, 8, 4, 2
    rows, columns = np.mgrid[0:window * down, 0:window * across]
    wave = np.sin(columns / 5.1 + .6 * np.sin(rows / 3.7)) + 1.1 * np.cos(rows / 3.9 - columns / 11) + .35 * np.sin((columns + 2 * rows) / 4.3)
    open_pixels = wave > -.18
    tapped = max((component(open_pixels, tuple(at)) for at in np.argwhere(open_pixels)[::9]), key=lambda region: region.sum())
    share = tapped.reshape(down, window, across, window).mean((1, 3)).ravel()
    live = int(np.abs(share - .6).argmin())
    s = Svg(880, 320, 'Labels held for a connected region',
            'An image cut into windows. One window holds a label for every pixel. The other windows hold labels for their border pixels only, and labels are joined across the seams.')
    s.rect(0, 0, 544, 320)
    s.head(20, 34, 'Labels in memory', '512 px windows')
    left, top = 20, 52
    place = lambda index: index * pitch + index // window * seam
    groups = defaultdict(list)
    for index in range(across * down):
        column, row = index % across, index // across
        s.rect(left + place(column * window) - 2, top + place(row * window) - 2, window * pitch + 3, window * pitch + 3, 'select' if index == live else 'well', 6)
    for (y, x), is_open in np.ndenumerate(open_pixels):
        on_border = x % window in (0, window - 1) or y % window in (0, window - 1)
        if on_border or y // window * across + x // window == live:
            tone = 'accent' if tapped[y, x] else 'mid' if is_open else 'card'
            groups[tone, 1].append((left + place(x), top + place(y)))
    cells(s, 'label', pitch - 1.4, 2.6, groups)
    for y in range(window * down):
        for x in range(window, window * across, window):
            if tapped[y, x] and tapped[y, x - 1]:
                s.rect(left + place(x) - seam - 3.4, top + place(y) + 2.8, seam + 5.4, 3, 'hot', 1.5)
    for y in range(window, window * down, window):
        for x in range(window * across):
            if tapped[y, x] and tapped[y - 1, x]:
                s.rect(left + place(x) + 2.8, top + place(y) - seam - 3.4, 3, seam + 5.4, 'hot', 1.5)
    width, height = 9504, 6336
    plane = math.ceil(width / 32) * height
    slots = 5 * math.ceil(width / 512) * math.ceil(height / 512) * 4 * 512
    kept = (plane + slots + 2 * math.ceil(slots / 32) + 2 * 512 * 512 // 32 + 41) * 4 / 2**20
    everything = width * height * 4 / 2**20
    s.rect(560, 0, 320, 320)
    s.head(580, 34, '61 megapixels')
    scale = 280 / everything
    limit = 580 + 128 * scale
    for at, name, size, tone in ((108, 'Every pixel', everything, 'mid'), (190, 'Window + borders', kept, 'accent')):
        s.label(580, at - 10, name)
        s.rect(580, at, size * scale, 26, tone, 8)
    s.text(580 + everything * scale - 10, 126, f'{everything:.0f} MiB', 14, 'on', 700, 'end')
    s.text(580 + kept * scale + 10, 208, f'{kept:.1f} MiB', 14, 'ink', 700)
    s.path(f'M{limit:.1f} 74V252', 'ink', dash='1 5')
    s.text(limit, 276, '128 MiB binding', 14, 'soft', anchor='middle')
    s.save('selections-labels.svg')


def gaps():
    s = Svg(880, 256, 'Closing gaps in line art',
            'A line end looks for another line inside a cone, at three distances. A drawing with gaps leaks at 16 pixels, closes at 32 pixels, and is cut in two at 48 pixels.')
    s.rect(0, 0, 286, 256)
    s.head(20, 34, 'Line end')
    end, scale, half = (92, 162), 3.05, math.radians(40)
    outward = lambda angle, reach: (end[0] + reach * scale * math.cos(angle), end[1] + reach * scale * math.sin(angle))
    tilt = -.3
    for reach, tone in ((48, 'well'), (32, 'pale'), (16, 'mid')):
        a, b = outward(tilt - half, reach), outward(tilt + half, reach)
        radius = reach * scale
        s.path(f'M{end[0]} {end[1]}L{a[0]:.1f} {a[1]:.1f}A{radius:.1f} {radius:.1f} 0 0 1 {b[0]:.1f} {b[1]:.1f}Z', tone, tone, 3)
    other = outward(tilt - .08, 39)
    s.path(f'M26 194C48 187 68 176 {end[0]} {end[1]}', 'ink', width=17)
    s.path(f'M{other[0]:.1f} {other[1]:.1f}C{other[0] + 18:.1f} {other[1] - 6:.1f} {other[0] + 28:.1f} {other[1] - 20:.1f} {other[0] + 34:.1f} {other[1] - 44:.1f}', 'ink', width=17)
    s.path(f'M26 194C48 187 68 176 {end[0]} {end[1]}', 'card', width=2)
    s.path(f'M{other[0]:.1f} {other[1]:.1f}C{other[0] + 18:.1f} {other[1] - 6:.1f} {other[0] + 28:.1f} {other[1] - 20:.1f} {other[0] + 34:.1f} {other[1] - 44:.1f}', 'card', width=2)
    s.path(f'M{end[0]} {end[1]}L{other[0]:.1f} {other[1]:.1f}', 'hot', width=4)
    for x, y in (end, other):
        s.dot(x, y, 5.5, 'hot')
    for reach in (16, 32, 48):
        x, y = outward(tilt + half, reach)
        s.text(x - 4, y + 20, str(reach), 14, 'ink', 600, 'middle')
    count = 720
    angle = np.linspace(0, 2 * np.pi, count, endpoint=False)
    bent = lambda value: np.sign(value) * np.abs(value) ** .62
    outline = np.stack([64 * bent(np.cos(angle)) + 5 * np.sin(angle), 50 * bent(np.sin(angle)) + 5 * np.cos(2 * angle)], 1)
    length = np.hypot(*(np.roll(outline, -1, 0) - outline).T)
    thickness = 5

    def opened(center, gap):
        reach, first, last = 0, center, center
        while reach < gap + thickness:
            reach += length[last % count]
            last += 1
            if reach < gap + thickness:
                first -= 1
                reach += length[first % count]
        return first, last

    beside = lambda x, y: int(np.hypot(*(outline - (x, y)).T).argmin())
    small, large = opened(beside(-70, -8), 11), opened(beside(70, 12), 27)
    wall, facing = beside(17, -60), beside(14, 60)
    inner_start, inner_far = outline[wall], outline[facing]
    span = math.dist(inner_start, inner_far)
    inner_end = inner_start + (inner_far - inner_start) * (1 - (42 + thickness) / span)
    pick = lambda first, last: outline[np.arange(first, last + 1) % count]
    first, second = sorted((small, large))
    strokes = [pick(first[1], second[0]), pick(second[1], first[0] + count), np.array([inner_start, inner_end])]
    seals = [(11, outline[small[0]], outline[small[1] % count]), (27, outline[large[0]], outline[large[1]]), (42, inner_end, inner_far)]

    def flooded(reach):
        size = 160
        grid = np.stack(np.meshgrid(np.arange(size) - size / 2, np.arange(size) - size / 2), -1)
        ink = np.zeros((size, size), bool)

        def draw(points, width):
            for a, b in zip(points[:-1], points[1:]):
                along = b - a
                t = np.clip(((grid - a) @ along) / max(along @ along, 1e-9), 0, 1)
                ink[np.hypot(*np.moveaxis(grid - a - t[..., None] * along, -1, 0)) <= width / 2] = True

        for points in strokes:
            draw(points[::6] if len(points) > 12 else points, thickness)
        for gap, a, b in seals:
            if gap <= reach:
                draw(np.stack([a, b]), 2)
        return component(~ink, (int(size / 2 + tap[1]), int(size / 2 + tap[0])))

    tap = np.array([-30., 4.])
    zoom, trace = 1.06, lambda points, x, y: 'M' + 'L'.join(f'{x + px * zoom:.1f} {y + py * zoom:.1f}' for px, py in points)
    for index, reach in enumerate((16, 32, 48)):
        x = 302 + index * 197
        s.rect(x, 0, 184, 256)
        s.head(x + 20, 34, f'{reach} px')
        region = flooded(reach)
        leaks = bool(region[0].any())
        assert leaks == (reach == 16)
        middle, level = x + 92, 148
        if leaks:
            s.rect(x + 12, 52, 160, 192, 'select', 12)
        else:
            low, high = sorted((wall, facing))
            halves = pick(low, high), pick(high, low + count)
            part = outline if reach == 32 else min(halves, key=lambda half: half[:, 0].mean())
            s.path(trace(part, middle, level) + 'Z', 'none', 'select', 0)
        for points in strokes:
            s.path(trace(points[::8] if len(points) > 12 else points, middle, level) + (f'L{middle + points[-1][0] * zoom:.1f} {level + points[-1][1] * zoom:.1f}' if len(points) > 12 else ''), 'ink', width=thickness * zoom)
        for gap, a, b in seals:
            if gap <= reach:
                s.path(trace(np.stack([a, b]), middle, level), 'hot', width=3.5)
        cx, cy = middle + tap[0] * zoom, level + tap[1] * zoom
        s.path(f'M{cx - 7:.1f} {cy:.1f}h14M{cx:.1f} {cy - 7:.1f}v14', 'accent', width=3.5)
    s.save('selections-gaps.svg')


def under_lines():
    s = Svg(880, 300, 'Filling under an antialiased line',
            'Left: the pixels under a line are split along its middle by their nearest open pixel. Right: edge pixels mixed from two colors keep their mixing share when one color is replaced.')
    s.rect(0, 0, 420, 300)
    s.head(20, 34, 'Nearest open pixel')
    pitch, columns, rows, left, top = 20, 19, 11, 20, 60
    edge = lambda y: (7.1 + .30 * y + .5 * math.sin(y / 2.4), 12.4 + .18 * y + .4 * math.sin(y / 2 + 1))
    ink = np.array([[edge(y + .5)[0] <= x + .5 <= edge(y + .5)[1] for x in range(columns)] for y in range(rows)])
    middle_row = np.array([(sum(edge(y + .5)) / 2) for y in range(-12, rows + 12)])
    open_pixels = [(x, y, x + .5 < sum(edge(y + .5)) / 2) for y in range(-12, rows + 12) for x in range(-4, columns + 4) if not edge(y + .5)[0] <= x + .5 <= edge(y + .5)[1]]
    groups, nearest = defaultdict(list), {}
    for y in range(rows):
        for x in range(columns):
            distance, _, _, other = min(((ox - x) ** 2 + (oy - y) ** 2, oy, ox, (ox, oy, side)) for ox, oy, side in open_pixels)
            nearest[x, y] = other
            tone = ('accent' if other[2] else 'mid') if ink[y, x] else ('select' if other[2] else 'well')
            groups[tone, 1].append((left + x * pitch, top + y * pitch))
    cells(s, 'pixel', pitch - 2, 4.5, groups)
    for side in (0, 1):
        s.path('M' + 'L'.join(f'{left + edge(y / 4)[side] * pitch - 1:.1f} {top + y / 4 * pitch - 1:.1f}' for y in range(rows * 4 + 1)), 'ink', width=2.5)
    sampled = next((x, 5) for x in range(columns) if ink[5, x] and nearest[x, 5][2] and not (ink[5, x + 1] and nearest[x + 1, 5][2]))
    found = nearest[sampled]
    center = lambda x, y: (left + x * pitch + 9, top + y * pitch + 9)
    (ax, ay), (bx, by) = center(*sampled), center(found[0], found[1])
    s.dot(ax, ay, 4, 'hot')
    s.arrow(f'M{ax:.1f} {ay:.1f}L{bx + 4:.1f} {by + (ay - by) * .06:.1f}', 'hot')

    encode = lambda v: np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 0) ** (1 / 2.4) - .055)
    decode = lambda v: np.where(v <= .04045, v / 12.92, ((v + .055) / 1.055) ** 2.4)
    shares = np.array([1, 1, .92, .68, .37, .12, 0, 0])
    seed_code, beyond_code = np.array([255., 255, 255]), np.array([46., 46, 50])
    mixed = shares[:, None] * decode(seed_code / 255) + (1 - shares[:, None]) * decode(beyond_code / 255)
    codes = np.round(encode(mixed) * 255)
    bounds = lambda code: (decode((code - .5) / 255), decode((code + .5) / 255))
    seed_low, seed_high = bounds(seed_code)
    beyond_low, beyond_high = bounds(beyond_code)
    recovered = []
    for code in codes:
        low, high = bounds(code)
        first = max(0, ((low - beyond_high) / (seed_high - beyond_high)).max())
        last = min(1, ((high - beyond_low) / (seed_low - beyond_low)).min())
        assert first <= last
        recovered.append((first + last) / 2)
    assert np.abs(np.array(recovered) - shares).max() < .01
    s.rect(436, 0, 444, 300)
    s.head(456, 34, 'Same share, new color')
    size, step, begin = 40, 46.6, 492
    for y in (60, 196):
        s.rect(begin - 6, y - 6, 8 * step - step + size + 12, size + 12, 'well', 12)
    for index, share in enumerate(recovered):
        x = begin + index * step
        cover = float(encode(np.array(share)))
        for y, tone in ((60, 'paper'), (196, 'hot')):
            s.rect(x, y, size, size, 'graphite', 8)
            if cover > .02:
                s.add(f'<path d="{rounded(box(x, y, size, size), 8)}" {paint(tone)} fill-opacity="{min(cover, 1):.3f}"/>')
        s.rect(x, 124, size, 48, 'well', 6)
        if share > .02:
            tall = max(48 * share, 4)
            s.rect(x, 172 - tall, size, tall, 'accent', 6)
    for y, name in ((86, '*P*'), (153, '*t*'), (222, '*P*′')):
        s.math(456, y, name)
    s.math(begin - 6, 276, '*P* = *tS* + (1 − *t*)*N*')
    s.math(860, 276, '*P*′ = *tF* + (1 − *t*)*N*', anchor='end')
    s.save('selections-under-lines.svg')


def matting():
    side = 32
    rows, columns = np.mgrid[0:side, 0:side] + .5
    fine = (np.mgrid[0:side * 6, 0:side * 6] + .5) / 6
    boundary = lambda y: 13.5 + 1.8 * np.sin(y / 4.6 + .4)
    solid = fine[1] < boundary(fine[0])
    strands = np.zeros_like(solid)
    for start, slope, bend, reach, wide in ((3, .10, .020, 11, .8), (8.2, -.16, .012, 13, .9), (13.5, .05, -.018, 12, .7), (17.6, .22, -.010, 12.5, .9), (23.2, -.08, .016, 13, .8), (27.6, .1, -.02, 10, .75)):
        along = fine[1] - boundary(start) + 1.5
        path = start + slope * along + bend * along**2
        taper = wide * (1 - np.clip(along / (reach + 1.5), 0, 1) * .55)
        strands |= (along > 0) & (along < reach + 1.5) & (np.abs(fine[0] - path) < taper / 2)
    truth = (solid | strands).reshape(side, 6, side, 6).mean((1, 3))
    hot, well, mid = (np.array([int(value[i:i + 2], 16) for i in (1, 3, 5)]) / 255 for value in ('#ed5b00', '#dedede', '#a3a3aa'))
    texture = np.clip(.42 + .42 * np.sin(rows / 3.1 + columns / 7) * np.cos(columns / 4.3 - rows / 9), 0, 1)
    backdrop = well + texture[..., None] * (mid - well)
    picture = np.round((truth[..., None] * hot + (1 - truth[..., None]) * backdrop) * 255) / 255
    edge = boundary(rows)
    opening = np.where(columns < edge - 3, 1., 0.)
    band = (columns >= edge - 3) & (columns < edge + 14.5)

    def shrunk(values, scale):
        return values.reshape(side // scale, scale, side // scale, scale, -1).mean((1, 3)).squeeze()

    def pairs():
        wanted, trust = opening.copy(), np.zeros((side, side))
        for y, x in zip(*np.nonzero(band)):
            color, ours, theirs = picture[y, x], [], []
            phase = (y % 3 * 3 + x % 3) / 9
            for ray in range(16):
                way = np.array([math.cos((phase + ray) * math.tau / 16), math.sin((phase + ray) * math.tau / 16)])
                inside = outside = None
                step = 1
                while step <= 140 and (inside is None or outside is None):
                    qx, qy = round(x + way[0] * step), round(y + way[1] * step)
                    if not (0 <= qx < side and 0 <= qy < side):
                        break
                    if not band[qy, qx]:
                        if opening[qy, qx] == 1 and inside is None:
                            inside = (picture[qy, qx], step)
                        if opening[qy, qx] == 0 and outside is None:
                            outside = (picture[qy, qx], step)
                    step += 1 if step < 20 else 2 if step < 64 else 4
                ours += [inside] if inside else []
                theirs += [outside] if outside else []
            near = [min((step for _, step in found), default=1e9) for found in (ours, theirs)]
            like = [min((float(np.linalg.norm(color - other)) for other, _ in found), default=1e9) for found in (ours, theirs)]
            best = (1e30, .5, 1., 0.)
            for our, our_step in ours:
                for their, their_step in theirs:
                    between = our - their
                    square = between @ between
                    share = float(np.clip((color - their) @ between / max(square, 1e-5), 0, 1))
                    error = float(np.linalg.norm(color - their - share * between))
                    far = (1 + .08 * our_step / max(near[0], 1)) * (1 + .08 * their_step / max(near[1], 1))
                    best = min(best, ((error + .015 * math.exp(-square / .015)) * far, share, error, math.sqrt(square)))
            _, share, miss, apart = best
            guess, sure = share, 0.
            if len(ours) >= 2 and len(theirs) >= 2:
                alike = [math.exp(-(value / .045) ** 2) for value in like]
                clear = float(np.clip(1 - 2 * min(alike) / (max(alike) + 1e-4), 0, 1))
                blend = math.exp(-(miss / .025) ** 2) * (1 - math.exp(-(apart / .2) ** 2)) * clear
                only = lambda same, unlike, distance: math.exp(-(same / .028) ** 2) * (1 - math.exp(-(unlike / .16) ** 2)) * (distance < 90)
                inside, outside = only(like[0], like[1], near[0]) * clear, only(like[1], like[0], near[1]) * clear
                sure = .2 * blend
                if inside > max(blend / 2, outside):
                    guess, sure = 1., .9 * inside
                elif outside > blend / 2:
                    guess, sure = 0., .9 * outside
            wanted[y, x], trust[y, x] = guess, sure
        return wanted, trust

    wanted, trust = pairs()

    def solve(scale, reach, passes, before):
        size = side // scale
        colors = shrunk(picture, scale)
        closed_in, closed_out = shrunk((~band & (opening == 1)).astype(float), scale), shrunk((~band & (opening == 0)).astype(float), scale)
        free = ((closed_in < 1 - 1e-3) & (closed_out < 1 - 1e-3)).ravel()
        guess = shrunk(np.where(band, wanted, opening) * np.where(band, trust, 0), scale).ravel()
        weight = shrunk(np.where(band, trust, 0), scale).ravel()
        count = size * size
        flat = colors.reshape(count, 3)
        matrix = np.zeros((count, count))
        for y in range(size):
            for x in range(size):
                members = np.array([yy * size + xx for yy in range(max(0, y - reach), min(size, y + reach + 1)) for xx in range(max(0, x - reach), min(size, x + reach + 1))])
                offset = flat[members] - flat[members].mean(0)
                total = len(members)
                inverse = np.linalg.inv(offset.T @ offset / total + np.eye(3) * 1e-6 / total)
                matrix[np.ix_(members, members)] += np.eye(total) - (1 + offset @ inverse @ offset.T) / total
        steps = list(dict.fromkeys(max(1, round(step / scale)) for step in (2, 5, 11, 23)))
        for index in range(count):
            y, x = divmod(index, size)
            for step in steps:
                for dx, dy in ((step, 0), (0, step), (step, step), (-step, step), (-step, 0), (0, -step), (-step, -step), (step, -step)):
                    if 0 <= x + dx < size and 0 <= y + dy < size:
                        other = (y + dy) * size + x + dx
                        difference = flat[index] - flat[other]
                        link = .25 / (4 * len(steps)) * math.exp(-(difference @ difference) / (2 * .025**2))
                        if link > 1e-4:
                            matrix[index, index] += link
                            matrix[index, other] -= link
        matrix += np.diag(weight)
        if before is None:
            answer = shrunk(opening, scale).ravel()
        else:
            coarse = before.shape[0]
            at = np.clip((np.arange(size) + .5) * coarse / size - .5, 0, coarse - 1)
            low = at.astype(int)
            high, share = np.minimum(low + 1, coarse - 1), at - low
            tall = before[low] * (1 - share[:, None]) + before[high] * share[:, None]
            answer = np.where(free, (tall[:, low] * (1 - share) + tall[:, high] * share).ravel(), shrunk(opening, scale).ravel())
        ease = np.maximum(np.diag(matrix), 1e-6)
        left = np.where(free, guess - matrix @ answer, 0)
        step = left / ease
        amount = left @ step
        for _ in range(passes):
            if amount <= 1e-11:
                break
            moved = np.where(free, matrix @ step, 0)
            length = amount / max(step @ moved, 1e-25)
            answer, left = answer + length * step, left - length * moved
            following = left @ (left / ease)
            step, amount = left / ease + following / amount * step, following
        return np.clip(answer, 0, 1).reshape(size, size)

    quarter = solve(4, 1, 45, None)
    half = solve(2, 2, 40, quarter)
    full = solve(1, 2, 45, half)
    print('matting mean error', np.abs(full - truth)[band].mean().round(4), 'worst', np.abs(full - truth)[band].max().round(3))
    s = Svg(880, 196, 'Refining a soft edge',
            'A picture with fine strands, the open band around its edge, and the coverage solved at a quarter, half and full working size, each starting from the one before.')
    card, gap, inner = 163.2, 16, 136
    names = ('*I* = *αF* + (1 − *α*)*B*', 'Open band', '¼ size', '½ size', 'Working size')
    for index, name in enumerate(names):
        x = index * (card + gap)
        s.rect(x, 0, card, 196)
        s.rect(x + 13.6, 14, inner, inner, 'well', 5)
        if '*' in name:
            s.math(x + card / 2, 176, name, 16, 'middle')
        else:
            s.label(x + card / 2, 176, name, 'middle')
    pitch = inner / side
    for index in (0, 1, 4):
        x = index * (card + gap) + 13.6
        s.add(f'<clipPath id="panel-{index}"><path d="{rounded(box(x, 14, inner, inner), 5)}"/></clipPath>')
    pixels(s, 0, 'mid', texture, 13.6, 14, pitch, 5)
    pixels(s, 0, 'hot', truth, 13.6, 14, pitch)
    x = card + gap + 13.6
    pixels(s, 1, 'accent', opening * ~band, x, 14, pitch)
    pixels(s, 1, 'warm', band.astype(float), x, 14, pitch)
    pixels(s, 4, 'accent', full, 4 * (card + gap) + 13.6, 14, pitch)
    for index, values, scale in ((2, quarter, 4), (3, half, 2)):
        groups = defaultdict(list)
        shaded(groups, 'accent', values, index * (card + gap) + 13.6, 14, pitch * scale)
        cells(s, f'dot-{scale}', pitch * scale - .6, scale * .9, groups)
    s.save('selections-matting.svg')


def snapping():
    distance, start, finish = 8., np.array([10., 40.]), np.array([70., 21.])
    contour = lambda x: 33.5 - .27 * (x - 34) + 4.4 * np.sin(x / 7.4 + .7) + 1.4 * np.sin(x / 3.1)
    length = float(np.hypot(*(finish - start)))
    spacing = max(distance / 16, length / 1999, 1)
    reach, margin = max(round(distance / spacing), 1), 14
    count = math.ceil((length - spacing / 2) / spacing)
    along = np.append(np.arange(count) * spacing, length)
    direction = (finish - start) / length
    normal = np.array([-direction[1], direction[0]])
    places = start + along[:, None] * direction
    offsets = (np.arange(2 * (reach + margin) + 1) - reach - margin) * spacing
    points = places[:, None] + offsets[None, :, None] * normal
    soft = lambda depth: np.clip(depth + .5, 0, 1)
    light = 88 - 38 * soft(points[..., 1] - contour(points[..., 0]))
    kernel = lambda sigma, half: (lambda w: w / w.sum())(np.exp(-np.arange(-half, half + 1) ** 2 / (2 * sigma**2)))
    blurred = np.apply_along_axis(lambda row: np.convolve(np.pad(row, 3, 'reflect'), kernel(.7, 3), 'valid'), 1, light)
    blurred = np.apply_along_axis(lambda row: np.convolve(np.pad(row, 6, 'reflect'), kernel(1.5, 6), 'valid'), 0, blurred)
    sums = np.pad(np.cumsum(blurred, 1), ((0, 0), (1, 0)))
    middle = np.arange(2 * reach + 1) + margin
    weights = ((1, 1), (2, 1), (4, .8), (8, .6))
    strength = sum(weight * np.abs((sums[:, middle] - sums[:, middle - size]) - (sums[:, middle + 1 + size] - sums[:, middle + 1])) / size for size, weight in weights) / 3.4
    strongest = strength.max(1)
    typical = np.maximum(np.convolve(np.pad(strongest, reach, 'reflect'), np.ones(2 * reach + 1) / (2 * reach + 1), 'valid'), 6)
    away = np.abs(np.arange(2 * reach + 1) - reach) / reach
    dim = np.clip(1 - strongest / 6, 0, 1)
    cost = 1 - np.minimum(strength / typical[:, None], 1) + .35 * away**2 + 1.5 * dim[:, None] * away + .02
    across = 2 * reach + 1
    best = np.full(across, 1e9)
    best[reach] = cost[0, reach]
    came = np.zeros(cost.shape, int)
    for row in range(1, len(cost)):
        options = np.full((7, across), 1e9)
        for turn in range(-3, 4):
            steep = abs(turn)
            for column in range(across):
                if 0 <= column - turn < across:
                    options[turn + 3, column] = best[column - turn] + cost[row, column] * math.sqrt(1 + steep**2) + .12 * steep + .05 * steep**2
        came[row] = options.argmin(0) - 3
        best = options.min(0)
    path, column = [], reach
    for row in range(len(cost) - 1, -1, -1):
        path.append(column)
        column -= came[row, column]
    path = np.array(path[::-1])
    found = places + ((path - reach) * spacing)[:, None] * normal

    s = Svg(880, 276, 'Snapping a drawn line to an edge',
            'Left: a straight drawn line near a curved edge, with samples taken across it. Right: the samples straightened into a strip, darker where the cost is higher, with the cheapest path through it.')
    s.rect(0, 0, 330, 276)
    s.head(20, 34, 'Drawn line')
    zoom, left, top = 4.1, 1, 16
    to = lambda p: (left + p[0] * zoom, top + p[1] * zoom)
    line = lambda ps: 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in map(to, ps))
    spread = np.linspace(5.2, 74.8, 90)
    shape = [to((x, contour(x))) for x in spread]
    right, bottom = shape[-1][0], 256
    s.path('M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in shape) + f'V{bottom - 10}Q{right:.1f} {bottom} {right - 10:.1f} {bottom}H{shape[0][0] + 10:.1f}Q{shape[0][0]:.1f} {bottom} {shape[0][0]:.1f} {bottom - 10}Z', 'none', 'pale', 0)
    for row in range(0, len(places), 4):
        s.path(line([places[row] - distance * normal, places[row] + distance * normal]), 'mid', width=1.5)
    s.path(line([start, finish]), 'ink', width=2.5, dash='1 6')
    s.path(line(found), 'accent', width=4)
    for p in (start, finish):
        s.dot(*to(p), 6, 'ink')
    s.rect(346, 0, 534, 276)
    s.head(366, 34, 'Cost')
    pitch = 486 / len(cost)
    groups = defaultdict(list)
    ranged = np.clip(cost.T / 1.35, 0, 1)
    origin = 58
    s.rect(366, origin - 4, 494, across * pitch + 7, 'paper', 8)
    shaded(groups, 'graphite', .8 * ranged**1.2, 370, origin, pitch, 12)
    cells(s, 'cost', pitch - 1, 1.8, groups)
    spot = lambda row, column: (370 + (row + .5) * pitch - .5, origin + (column + .5) * pitch - .5)
    s.path('M' + 'L'.join('{:.1f} {:.1f}'.format(*spot(row, column)) for row, column in enumerate(path)), 'accent', width=4)
    for row in (0, len(cost) - 1):
        s.dot(*spot(row, reach), 5, 'accent')
    s.math(366, 246, 'min Σ *c*(*d*) √(1 + *t*²) + bend(*t*)')
    s.math(860, 246, '|*t*| ≤ 3', anchor='end')
    s.save('selections-snapping.svg')


for draw in (labels, gaps, under_lines, matting, snapping):
    draw()

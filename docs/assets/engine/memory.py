import math
from kit import Svg, paint

TILE = 256


def pointer_path(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def empty_cell(s, x, y, w, h, r):
    s.path(f'M{x + r} {y}H{x + w - r}Q{x + w} {y} {x + w} {y + r}V{y + h - r}Q{x + w} {y + h} {x + w - r} {y + h}'
           f'H{x + r}Q{x} {y + h} {x} {y + h - r}V{y + r}Q{x} {y} {x + r} {y}Z', 'mid', width=1.5, dash='4 5')


def tile_map(s, x, y, selected, tone):
    for row in range(3):
        for column in range(4):
            s.rect(x + column * 21, y + row * 21, 18, 18, tone if (column, row) == selected else 'pale', 5)


def tile_backing():
    s = Svg(880, 312, 'One tile, moving bytes',
            'The drawing, an undo step and a save share one tile handle. Its bytes move from the GPU page to RAM to disk while the handle stays the same.')
    s.rect(0, 0, 208, 312)
    s.rect(232, 0, 648, 312)
    bar_y, bar_h = 20, 44
    for index, name in enumerate(('Drawing', 'Undo', 'Save')):
        y = 20 + index * 96
        tile_map(s, 20, y, (2, 1), 'accent')
        s.label(116, y + 36, name)
    s.rect(252, bar_y, 608, bar_h, 'select', 12)
    s.label(272, bar_y + 27, 'Tile')
    s.math(326, bar_y + 27, 'id, format, length, CRC32', 15)
    rows = dict(GPU=104, RAM=176, Disk=248)
    for name, y in rows.items():
        s.label(252, y + 27, name)
    columns = (('Edit', 340), ('Readback', 482), ('Checkpoint', 624), ('Evict', 766))
    held = {'Edit': 'GPU', 'Readback': 'RAM', 'Checkpoint': 'Disk', 'Evict': 'Disk'}
    size = 44
    for name, x in columns:
        s.text(x, 90, name, 14, 'soft')
        for row, y in rows.items():
            present = row == held[name] or row == 'GPU' and name in ('Readback', 'Checkpoint')
            if row == 'Disk' and present:
                for part, tone in enumerate(('pale', 'accent', 'pale')):
                    s.rect(x + part * 23, y, 20, size, tone, 6)
            elif present:
                s.rect(x, y, size, size, 'hot' if name == 'Edit' else 'accent' if row == held[name] else 'mid', 11)
            else:
                empty_cell(s, x, y, 66 if row == 'Disk' else size, size, 11 if row != 'Disk' else 9)
    s.arrow(f'M{columns[0][1] + 52} {rows["GPU"] + 34}L{columns[1][1] - 9} {rows["RAM"] + 14}', 'hot')
    s.text(columns[0][1] + 100, rows['GPU'] + 44, 'LZ4', 14, 'soft')
    s.arrow(f'M{columns[1][1] + 52} {rows["RAM"] + 34}L{columns[2][1] - 9} {rows["Disk"] + 14}', 'hot')
    s.text(columns[1][1] + 100, rows['RAM'] + 44, 'sync', 14, 'soft')
    s.save('memory-tile.svg')


def simulate_eviction():
    texels = TILE * TILE
    page_bytes = texels * 8
    capacity = 9
    value = lambda layers: texels * layers / page_bytes
    inflation, clock, evictions = 0.0, 0, 0
    resident, dots, floor, tracks = {}, [], [(0, 0.0)], {'used': [], 'idle': []}
    cheap = [(f'cheap{index}', 4 + 3 * (index % 4)) for index in range(12)]
    layers = {'used': 80, 'idle': 80, **dict(cheap)}
    finished = {}

    def use(name):
        nonlocal inflation, clock, evictions
        clock += 1
        if name not in resident and len(resident) == capacity:
            victim = min(resident, key=resident.get)
            inflation = max(inflation, resident.pop(victim)[0])
            evictions += 1
            floor.append((evictions, inflation))
            if victim in tracks:
                finished[victim] = evictions
        resident[name] = (inflation + value(layers[name]), clock)
        if name in tracks:
            tracks[name].append((evictions, resident[name][0]))
        else:
            dots.append((evictions, resident[name][0]))

    use('used')
    use('idle')
    step = 0
    while evictions < 116:
        use(cheap[(step * 5) % len(cheap)][0])
        step += 1
        if step % 24 == 0:
            use('used')
    return dots, floor, tracks, finished, evictions


def eviction():
    dots, floor, tracks, finished, total = simulate_eviction()
    s = Svg(880, 312, 'GreedyDual-Size over time',
            'The base L rises with every eviction. A page in use is lifted with it; an equally expensive idle page is overtaken and evicted.')
    s.rect(0, 0, 880, 312)
    left, right, bottom, top = 64, 700, 268, 24
    peak = max(priority for _, priority in tracks['used'])
    at = lambda point: (left + (right - left) * point[0] / total, bottom - (bottom - top - 8) * point[1] / peak)
    s.path(f'M{left} {top}V{bottom}H{right}', 'mid', width=2)
    s.text(left, 294, 'evictions', 14, 'soft')
    s.add(f'<text x="38" y="{bottom}" font-size="14" {paint("soft")} transform="rotate(-90 38 {bottom})">priority</text>')
    for point in dots:
        x, y = at(point)
        s.dot(x, y, 2.6, 'mid')
    steps = [at(floor[0])]
    for point in floor[1:]:
        x, y = at(point)
        steps += [(x, steps[-1][1]), (x, y)]
    s.path(pointer_path(steps), 'ink', width=2.5)
    end = finished['idle']
    idle = [at(tracks['idle'][0]), at((end, tracks['idle'][0][1]))]
    s.path(pointer_path(idle), 'hot', width=3)
    s.dot(*idle[1], 6, 'hot')
    track = tracks['used']
    lifted = [at(track[0])]
    for point in track[1:]:
        x, y = at(point)
        lifted += [(x, lifted[-1][1]), (x, y)]
    lifted.append((right, lifted[-1][1]))
    s.path(pointer_path(lifted), 'accent', width=3)
    s.label(716, lifted[-1][1] + 5, '80 layers, in use')
    s.label(idle[1][0] + 14, idle[1][1] + 5 + 22, '80 layers, idle')
    cheap_y = sum(at(point)[1] for point in dots[-12:]) / 12
    s.label(716, cheap_y - 2, '4 to 13 layers')
    s.math(716, steps[-1][1] + 20, '*L*', 17)
    s.save('memory-eviction.svg')


def decode():
    s = Svg(880, 330, 'Decode order and stroke lead',
            'Left, tiles numbered in the order workers take them, nearest the view center first. Right, tiles requested ahead of a moving pen.')
    s.rect(0, 0, 428, 330)
    s.rect(452, 0, 428, 330)
    pitch, cell, columns, rows = 43, 39, 9, 6
    s.head(20, 34, 'Order')
    s.head(472, 34, 'Ahead of the pen')
    origin = (22, 54)
    view = (1.14 * TILE, .14 * TILE, 6.8 * TILE, 4.78 * TILE)
    center = ((view[0] + view[2]) / 2, (view[1] + view[3]) / 2)
    overlaps = lambda column, row, area: (column + 1) * TILE > area[0] and column * TILE < area[2] and (row + 1) * TILE > area[1] and row * TILE < area[3]
    visible = [(column, row) for row in range(rows) for column in range(columns) if overlaps(column, row, view)]
    distance = lambda tile: (tile[0] * TILE + TILE / 2 - center[0]) ** 2 + (tile[1] * TILE + TILE / 2 - center[1]) ** 2
    order = {tile: index + 1 for index, tile in enumerate(sorted(visible, key=distance))}
    for row in range(rows):
        for column in range(columns):
            rank = order.get((column, row))
            x, y = origin[0] + column * pitch, origin[1] + row * pitch
            tone = 'pale' if rank is None else 'accent' if rank <= 3 else 'select'
            s.rect(x, y, cell, cell, tone, 10)
            if rank:
                s.text(x + cell / 2, y + 25, str(rank), 14, 'on' if rank <= 3 else 'ink', 600, 'middle')
    scale = pitch / TILE
    s.rect(origin[0] + view[0] * scale - 2, origin[1] + view[1] * scale - 2, (view[2] - view[0]) * scale, (view[3] - view[1]) * scale, 'none', 10, 'ink', 2.5)

    origin = (474, 54)
    radius = .3 * TILE
    previous, now = (1.4 * TILE, 4.3 * TILE), (2.25 * TILE, 3.7 * TILE)
    damage = (previous[0] - radius, now[1] - radius, now[0] + radius, previous[1] + radius)
    heading = (now[0] - previous[0], now[1] - previous[1])
    speed = math.hypot(*heading)
    stretch = (speed + TILE) / speed
    lead = tuple(part * stretch for part in heading)
    steps = math.ceil(max(abs(lead[0]), abs(lead[1])) / TILE)
    swept = [tuple(damage[side] + lead[side % 2] * step / steps for side in range(4)) for step in range(steps + 1)]
    for row in range(rows):
        for column in range(columns):
            tone = 'warm' if overlaps(column, row, damage) else 'select' if any(overlaps(column, row, area) for area in swept) else 'pale'
            s.rect(origin[0] + column * pitch, origin[1] + row * pitch, cell, cell, tone, 10)
    place = lambda point: (origin[0] + point[0] * scale - 2, origin[1] + point[1] * scale - 2)
    for area in swept[1:]:
        x, y = place(area[:2])
        empty = ((area[2] - area[0]) * scale, (area[3] - area[1]) * scale)
        s.add(f'<rect x="{x:.1f}" y="{y:.1f}" width="{empty[0]:.1f}" height="{empty[1]:.1f}" rx="10" {paint("none", "accent")} stroke-width="1.8" stroke-dasharray="4 5"/>')
    start, end = place(previous), place(now)
    s.path(f'M{start[0]:.1f} {start[1]:.1f}L{end[0]:.1f} {end[1]:.1f}', 'hot', width=2 * radius * scale)
    ahead = place((now[0] + lead[0], now[1] + lead[1]))
    s.arrow(f'M{end[0]:.1f} {end[1]:.1f}L{ahead[0]:.1f} {ahead[1]:.1f}', 'ink')
    s.save('memory-decode.svg')


def waiting():
    s = Svg(880, 312, 'A refused request waits for one release',
            'A request over the limit is refused once, two marked pages are freed as the GPU finishes with them, and the request is admitted on one wake. A stroke can take the reserve the display is not using.')
    s.rect(0, 0, 560, 312)
    s.rect(584, 0, 296, 312)
    left, right, floor, top = 24, 536, 236, 24
    limit = 100
    level = lambda value: floor - (floor - top - 26) * value / limit
    refused, first, second = 150, 262, 372
    s.head(24, 34, 'Used memory')
    s.path(f'M{left} {level(limit):.1f}H{right}', 'soft', width=2, dash='2 6')
    s.text(right, level(limit) - 8, 'limit', 14, 'soft', anchor='end')
    kept, victims, request = 58, (20, 16), 34
    gap = 2
    s.rect(left, level(kept), right - left, floor - level(kept), 'mid', 8)
    base = kept
    for amount, until in zip(victims, (second, first)):
        y, height = level(base + amount), level(base) - level(base + amount) - gap
        s.rect(left, y, refused - left - gap, height, 'mid', 8)
        s.rect(refused, y, until - refused, height, 'pale', 8)
        base += amount
    y, height = level(kept + request), level(kept) - level(kept + request) - gap
    s.rect(second + gap, y, right - second - gap, height, 'accent', 8)
    s.text((second + right) / 2, y + height / 2 + 5, 'admitted', 14, 'on', 600, 'middle')
    s.dot(refused, 268, 6, 'hot')
    s.path(f'M{refused + 12} 268H{second - 16}', 'mid', width=2, dash='2 6')
    s.dot(second, 268, 6, 'accent')
    s.text(refused, 294, 'refused', 14, 'soft', anchor='middle')
    s.text(second, 294, 'wake', 14, 'soft', anchor='middle')
    s.text((refused + second) / 2, 294, 'asleep', 14, 'soft', anchor='middle')

    s.head(604, 34, 'Stroke lane')
    segments = (('Paint', 66, 'mid', 'mid'), ('Display', 78, 'mid', 'mid'), ('One unit', 28, 'pale', 'pale'), ('Reserve', 56, 'select', 'hot'))
    base = 292
    for name, height, before, after in segments:
        s.rect(604, base - height, 62, height - 3, before, 10)
        s.rect(798, base - height, 62, height - 3, after, 10)
        if name == 'Reserve':
            s.arrow(f'M676 {base - height / 2:.1f}H786', 'hot')
            s.text(732, base - height / 2 - 11, 'lent', 14, 'soft', anchor='middle')
        else:
            s.text(732, base - height / 2 + 4, name, 14, 'soft', anchor='middle')
        base -= height
    s.save('memory-wait.svg')


GIB, MIB = 1 << 30, 1 << 20


def simulate_limit():
    total, floor = 8 * GIB, 384 * MIB
    share, reserve = total * 45 // 100, max(total * 15 // 100, 768 * MIB)
    band = reserve // 4
    wanted = 3.2 * GIB
    samples, limit, last_growth, tripped, trace = [], None, 0, False, []
    others = lambda second: (4.55 if second == 14 else 2.0 if second < 30 else 4.6 if second < 62 else 1.6) * GIB
    for second in range(0, 121):
        ours = min(wanted, limit if limit is not None else wanted)
        available = total - others(second) - ours
        samples = ([available] + samples)[:3]
        low, high = min(samples), max(samples)
        target = max(min(share, max(ours + high - reserve - band, 0)), floor)
        if limit is None:
            limit, last_growth = target, second
        elif len(samples) == 3 and high < reserve:
            if not tripped:
                limit, last_growth, tripped = max(min(target, limit * 3 / 4), floor), second, True
            elif target < limit:
                limit, last_growth = target, second
        else:
            tripped = False
            if target < limit * .9:
                limit, last_growth = target, second
            elif second - last_growth >= 5 and limit < target and low >= reserve + band:
                limit, last_growth = min(target, limit * 1.1), second
        limit = min(limit, share)
        trace.append((second, max(available, 0), limit))
    return trace, reserve


def distribute(available, demands):
    grants, remaining = [0] * len(demands), available
    while True:
        short = [index for index, demand in enumerate(demands) if demand > grants[index]]
        if not short or not remaining:
            return grants
        share = max(remaining // len(short), 1)
        for index in short:
            added = min(demands[index] - grants[index], share, remaining)
            grants[index] += added
            remaining -= added


def budget():
    s = Svg(880, 312, 'The process limit and its shares',
            'Left, the memory limit falls quickly when free memory runs out and recovers in ten percent steps. Right, class order and max-min shares divide it.')
    s.rect(0, 0, 428, 312)
    s.rect(452, 0, 428, 312)
    s.head(20, 34, 'Process limit')
    trace, reserve = simulate_limit()
    left, right, bottom, top = 36, 404, 268, 66
    ceiling = max(max(available, limit) for _, available, limit in trace)
    at = lambda second, value: (left + (right - left) * second / 120, bottom - (bottom - top) * value / ceiling)
    s.path(f'M{left} {top - 8}V{bottom}H{right}', 'mid', width=2)
    s.path(f'M{left} {at(0, reserve)[1]:.1f}H{right}', 'soft', width=1.6, dash='2 6')
    s.path(pointer_path([at(second, available) for second, available, _ in trace]), 'mid', width=2)
    steps = [at(0, trace[0][2])]
    for second, _, limit in trace[1:]:
        x, y = at(second, limit)
        steps += [(x, steps[-1][1]), (x, y)]
    s.path(pointer_path(steps), 'accent', width=3)
    s.text(left, 294, '0', 14, 'soft')
    s.text(right, 294, '120 s', 14, 'soft', anchor='end')
    s.text(at(98, 0)[0], at(0, reserve)[1] + 19, 'reserve', 14, 'soft', anchor='middle')
    s.text(at(76, 0)[0], top + 10, 'free', 14, 'soft')
    s.text(at(46, 0)[0], at(0, trace[46][2])[1] - 10, 'limit', 14, 'accent', 600, 'middle')

    s.head(472, 34, 'Shares')
    classes = (('Pinned', ('Art', 'Undo'), (700, 420)), ('Visible', ('Upload', 'Samples', 'Paint', 'Display'), (160, 512, 1500, 1900)), ('Warm', ('Tabs', 'Files'), (520, 200)))
    remaining = 3686
    scale = 176 / 1900
    base, x, width = 244, 472, 38
    for name, owners, demands in classes:
        grants = distribute(remaining, demands)
        remaining -= sum(grants)
        start = x
        for demand, grant in zip(demands, grants):
            s.rect(x, base - demand * scale, width, demand * scale, 'pale', 9)
            if grant:
                s.rect(x, base - grant * scale, width, grant * scale, 'accent', 9)
            x += width + 6
        end = x - 6
        s.path(f'M{start} {base + 10}H{end}', 'mid', width=2)
        s.label((start + end) / 2, base + 32, name, 'middle')
        if name == 'Visible':
            level = base - max(grants) * scale
            s.path(f'M{start} {level:.1f}H{end}', 'ink', width=2, dash='2 6')
            s.text(start, level - 9, 'equal share', 14, 'soft')
        x += 20
    s.save('memory-budget.svg')


tile_backing()
eviction()
decode()
waiting()
budget()

from kit import Svg, paint

WORKERS = 3
QUIET = 200
BACKGROUND_QUIET = 1000
ORDER = ('Required', 'StartupBrush', 'Validation', 'Ordered', 'Visible', 'Anticipated', 'Background')
HELD_FRONT = 3


def block(s, x, y, w, h, value, tone, ink='ink'):
    s.rect(x, y, w, h, tone, 10)
    s.text(x + w / 2, y + h / 2 + 5, value, 14, ink, 600, 'middle')


def gates():
    s = Svg(880, 304, 'Two gates in one compile order',
            'Pipelines compile in one order: drawing, glass, brush, edit capture, then the rest. The drawing shows after glass. '
            'A pen contact that starts earlier than the second gate is held whole and painted from its first sample.')
    s.rect(0, 0, 880, 304)
    left, gap, top, height = 104, 8, 60, 44
    needed = (('Drawing', 122), ('Glass', 88), ('Brush', 138), ('Edits', 88))
    later = (('Saving', 82), ('Eraser', 82), ('Next tool', 104))
    spans, x = {}, left
    for index, (name, width) in enumerate(needed + later):
        tone, ink = ('accent', 'on') if index < 2 else ('select', 'ink') if index < 4 else ('well', 'ink')
        block(s, x, top, width, height, name, tone, ink)
        spans[name] = (x, x + width)
        x += width + gap
    shown, paints = spans['Glass'][1] + gap / 2, spans['Edits'][1] + gap / 2
    right = spans['Next tool'][1]
    s.label(24, top + 27, 'Compile')
    for gate, value in ((shown, 'cover lifts'), (paints, 'brush ready')):
        s.path(f'M{gate} 46V256', 'soft', width=1.5, dash='4 5')
        s.text(gate, 34, value, 14, 'ink', 600, 'middle')
    screen, pen = 140, 212
    s.label(24, screen + 27, 'Screen')
    s.rect(left, screen, shown - left - 6, height, 'well', 10)
    s.text((left + shown) / 2, screen + 27, 'cover', 14, 'soft', 400, 'middle')
    s.rect(shown + 6, screen, right - shown - 6, height, 'accent', 10)
    s.text((shown + paints) / 2, screen + 27, 'drawing', 14, 'on', 600, 'middle')
    s.label(24, pen + 37, 'Pen')
    begin, spacing = shown + 46, 15
    for x, value in (((begin + paints) / 2, 'held'), ((paints + right) / 2, 'painted')):
        s.text(x, pen + 68, value, 14, 'soft', 400, 'middle')
    count = int((right - 14 - begin) / spacing)
    wave = lambda index: pen + 32 + 13 * (1 if index % 14 < 7 else -1) * (1 - abs((index % 7) - 3.5) / 3.5)
    for index in range(count + 1):
        px = begin + index * spacing
        if px < paints - 8:
            s.add(f'<circle cx="{px:.1f}" cy="{wave(index):.1f}" r="4.2" {paint("card", "hot")} stroke-width="2"/>')
        elif px > paints + 8:
            s.dot(px, wave(index), 5.2, 'hot')
    s.save('shader-startup-gates.svg')


def simulate(total):
    durations = {
        'display': (150, 210, 120, 170, 240, 130), 'brush': (260, 300, 190, 220), 'ribbon': (170,),
        'eraser': (150, 160, 190, 170), 'next': (190,), 'idle': (240, 180, 260, 210, 250), 'second': (300, 210, 250, 180),
    }
    classes = dict(display='Required', brush='StartupBrush', ribbon='Ordered', eraser='Visible', next='Anticipated', idle='Background', second='StartupBrush')
    arrivals = {0: ('display', 'brush', 'ribbon', 'eraser', 'next', 'idle'), 3040: ('second',)}
    strokes = [(1180, 1560), (3040, 3040)]
    queue, running, finished, sequence, activity = [], [], [], 0, -BACKGROUND_QUIET
    required = lambda name: ORDER.index(name) < HELD_FRONT
    for now in range(0, total, 2):
        for name in arrivals.get(now, ()):
            for duration in durations[name]:
                sequence += 1
                queue.append((ORDER.index(classes[name]), sequence, classes[name], duration))
        if any(begin <= now <= end for begin, end in strokes):
            activity = now
        for job in [job for job in running if job['end'] <= now]:
            running.remove(job)
            finished.append(job)
            if required(job['class']):
                activity = now
        while True:
            quiet = {'Visible': QUIET, 'Anticipated': BACKGROUND_QUIET, 'Background': BACKGROUND_QUIET}
            allowed = [job for job in queue if now - activity >= quiet.get(job[2], 0)]
            if not allowed:
                break
            chosen = min(allowed)
            busy = [job for job in running if required(job['class'])]
            if required(chosen[2]):
                if len(busy) >= WORKERS:
                    break
                lane = next(lane for lane in range(WORKERS) if lane not in [job['lane'] for job in busy])
            else:
                if running or any(required(job[2]) for job in queue):
                    break
                lane = WORKERS
            queue.remove(chosen)
            running.append(dict(lane=lane, begin=now, end=now + chosen[3], **{'class': chosen[2]}))
    for job in running:
        finished.append(dict(job, end=min(job['end'], total)))
    return finished, strokes


def queue():
    total = 3760
    jobs, strokes = simulate(total)
    s = Svg(880, 322, 'One compile queue over time',
            'Three required compiles run at once. Optional compiles run one at a time, after 200 ms or one second without input. '
            'Compiles for a newly chosen brush start while an optional one is still running.')
    s.rect(0, 0, 880, 322)
    left, right, top, lane_height, lane_gap = 112, 856, 78, 36, 8
    at = lambda time: left + (right - left) * time / total
    lane_top = lambda lane: top + lane * (lane_height + lane_gap) + (14 if lane == WORKERS else 0)
    s.label(24, 47, 'Input')
    for lane in range(WORKERS + 1):
        s.rect(left, lane_top(lane), right - left, lane_height, 'frame', 9)
    s.label(24, lane_top(1) + 23, 'Required')
    s.label(24, lane_top(WORKERS) + 23, 'Optional')
    tones = dict(Required='accent', StartupBrush='accent', Ordered='mid', Visible='mid', Anticipated='pale', Background='pale')
    for job in jobs:
        x, end = at(job['begin']) + 1.5, at(job['end']) - 1.5
        s.rect(x, lane_top(job['lane']) + 4, end - x, lane_height - 8, tones[job['class']], 7)
    begin, end = strokes[0]
    s.path(f'M{at(begin)} 42H{at(end)}', 'hot', width=9)
    s.dot(at(strokes[1][0]), 42, 5, 'hot')
    base = lane_top(WORKERS) + lane_height
    for quiet, value in ((QUIET, '+200 ms'), (BACKGROUND_QUIET, '+1 s')):
        x = at(end + quiet)
        s.path(f'M{x} 62V{base}', 'soft', width=1.5, dash='4 5')
        s.text(x - 12, 47, value, 14, 'ink', 600)
    axis = base + 20
    s.path(f'M{left} {axis}H{right}', 'mid', width=1.5)
    for second in range(4):
        s.path(f'M{at(second * 1000)} {axis}V{axis + 6}', 'mid', width=1.5)
        s.text(at(second * 1000), axis + 24, f'{second} s' if second else '0', 14, 'soft', 400, 'middle' if second else 'start')
    s.save('shader-startup-queue.svg')


def variants():
    s = Svg(880, 280, 'Which kernel draws a batch',
            'Batches differ in tip size and in whether they hold a stroke end. One kernel with all the code draws every batch, '
            'two draw them by tip size, and four exact kernels take over once they have compiled.')
    fine_ends, ends, fine, base = ('fine + ends', 'accent', 'on'), ('ends', 'select', 'ink'), ('fine', 'well', 'ink'), ('base', 'pale', 'ink')
    panels = (('1 kernel', ((0, 0, 2, 2, *fine_ends),)),
              ('2 kernels', ((0, 0, 2, 1, *fine_ends), (0, 1, 2, 1, *ends))),
              ('4 kernels', ((0, 0, 1, 1, *fine), (1, 0, 1, 1, *fine_ends), (0, 1, 1, 1, *base), (1, 1, 1, 1, *ends))))
    cell_w, cell_h, gap, panel_gap, grid_top = 115, 82, 6, 20, 86
    width = 2 * cell_w + gap
    start = 856 - 3 * width - 2 * panel_gap
    s.rect(0, 0, 880, 280)
    for row, value in enumerate(('&lt; 8 px', '≥ 8 px')):
        s.label(24, grid_top + row * (cell_h + gap) + cell_h / 2 + 5, value)
    for index, (title, regions) in enumerate(panels):
        x = start + index * (width + panel_gap)
        s.text(x + width / 2, 34, title, 17, 'ink', 700, 'middle')
        for column, value in enumerate(('body', 'end')):
            s.text(x + column * (cell_w + gap) + cell_w / 2, 68, value, 14, 'soft', 400, 'middle')
        for column, row, across, down, value, tone, ink in regions:
            w, h = across * cell_w + (across - 1) * gap, down * cell_h + (down - 1) * gap
            rx, ry = x + column * (cell_w + gap), grid_top + row * (cell_h + gap)
            s.rect(rx, ry, w, h, tone, 14)
            s.text(rx + w / 2, ry + h / 2 + 5, value, 15, ink, 600, 'middle')
    s.save('shader-startup-variants.svg')


def saved():
    s = Svg(880, 440, 'What the next launch repeats',
            'On Vulkan the file holds GPU code, found from the SPIR-V. On Direct3D 12 it holds DXIL, found from the HLSL, and the driver '
            'still translates it. A record is a key, a length and the bytecode.')
    s.rect(0, 0, 880, 288)
    columns = {'WGSL': 144, 'SPIR-V': 342, 'HLSL': 342, 'MSL': 342, 'DXIL': 540, 'GPU code': 738}
    width, height = 118, 44
    rows = (('Vulkan', ('WGSL', 'SPIR-V', 'GPU code'), 'GPU code'), ('Direct3D 12', ('WGSL', 'HLSL', 'DXIL', 'GPU code'), 'DXIL'),
            ('Metal', ('WGSL', 'MSL', 'GPU code'), None), ('WebGPU', ('WGSL', 'GPU code'), None))
    for index, (name, stages, kept) in enumerate(rows):
        y = 24 + index * 65
        s.label(24, y + 27, name)
        for before, after in zip(stages, stages[1:]):
            x, end = columns[before] + width + 8, columns[after] - 9
            if after == kept or not kept and after == 'GPU code':
                s.path(f'M{x} {y + height / 2}H{end}', 'soft', width=2, dash='4 6')
            else:
                s.arrow(f'M{x} {y + height / 2}H{end}', 'hot')
        for stage in stages:
            tone, ink = ('accent', 'on') if stage == kept else ('select', 'ink') if not kept and stage == 'GPU code' else ('well', 'ink')
            block(s, columns[stage], y, width, height, stage, tone, ink)
    s.rect(0, 312, 880, 128)
    s.head(24, 344, 'File', 'Direct3D 12')
    y, x = 368, 24
    for value, w, tone, ink in (('CAPYPLC1', 100, 'well', 'ink'), ('length', 74, 'well', 'ink'), ('CRC-32', 78, 'well', 'ink'), ('compiler', 86, 'select', 'ink'),
                                ('key', 60, 'mid', 'on'), ('length', 74, 'pale', 'ink'), ('DXIL', 120, 'accent', 'on'),
                                ('key', 60, 'mid', 'on'), ('length', 74, 'pale', 'ink'), ('DXIL', 70, 'accent', 'on')):
        block(s, x, y, w, 48, value, tone, ink)
        x += w + 4
    s.save('shader-startup-saved.svg')


def tests_before_return():
    s = Svg(880, 330, 'Copies of the rest of a shader',
            'Three conditions joined with &amp;&amp; branch three times, and the compiler places a copy of the remaining shader in each branch. '
            'Joined with &amp; they are one test and one branch.')
    s.rect(0, 0, 548, 330)
    s.rect(572, 0, 308, 330)
    s.math(24, 36, '*a* &amp;&amp; *b* &amp;&amp; *c*', 17)
    s.math(596, 36, '*a* &amp; *b* &amp; *c*', 17)
    test_y, rest_y, rest_h = 84, 170, 136

    def test(x, value):
        s.dot(x, test_y, 22, 'select')
        s.math(x, test_y + 6, f'*{value}*' if len(value) == 1 else value, 17, 'middle')

    def rest(x, w):
        s.rect(x - w / 2, rest_y, w, rest_h, 'hot', 14)
        s.text(x, rest_y + rest_h / 2 + 5, 'rest', 15, 'on', 700, 'middle')

    spots = (76, 208, 340)
    for index, (x, value) in enumerate(zip(spots, 'abc')):
        test(x, value)
        s.arrow(f'M{x} {test_y + 28}V{rest_y - 9}')
        rest(x, 104)
        end = spots[index + 1] - 30 if index < 2 else 424
        s.arrow(f'M{x + 28} {test_y}H{end}')
    block(s, 432, test_y - 21, 92, 42, 'return', 'accent', 'on')
    x = 648
    s.rect(x - 42, test_y - 22, 84, 44, 'select', 22)
    s.math(x, test_y + 6, '*a* &amp; *b* &amp; *c*', 15, 'middle')
    s.arrow(f'M{x} {test_y + 28}V{rest_y - 9}')
    rest(x, 104)
    s.arrow(f'M{x + 48} {test_y}H755')
    block(s, 764, test_y - 21, 92, 42, 'return', 'accent', 'on')
    s.save('shader-startup-drivers.svg')


gates()
queue()
variants()
saved()
tests_before_return()

import math
from kit import Svg, paint

MASK = (1 << 64) - 1
TEXTURE_BUDGET, LARGEST_SIDE = 96 << 20, 512
OMEGA, FIRST_FRAME = math.sqrt(324), 1 / 60


def turn_left(value, bits):
    return ((value << bits) | (value >> (64 - bits))) & MASK


def sip_round(a, b, c, d):
    a = (a + b) & MASK
    b = turn_left(b, 13) ^ a
    a = turn_left(a, 32)
    c = (c + d) & MASK
    d = turn_left(d, 16) ^ c
    a = (a + d) & MASK
    d = turn_left(d, 21) ^ a
    c = (c + b) & MASK
    b = turn_left(b, 17) ^ c
    return a, b, turn_left(c, 32), d


def sip13(data):
    state = 0x736f6d6570736575, 0x646f72616e646f6d, 0x6c7967656e657261, 0x7465646279746573
    padded = data + bytes(7 - len(data) % 8) + bytes([len(data) & 255])
    for start in range(0, len(padded), 8):
        word = int.from_bytes(padded[start:start + 8], 'little')
        a, b, c, d = sip_round(*state[:3], state[3] ^ word)
        state = a ^ word, b, c, d
    a, b, c, d = state
    state = a, b, c ^ 0xff, d
    for _ in range(3):
        state = sip_round(*state)
    return state[0] ^ state[1] ^ state[2] ^ state[3]


def field(value):
    if isinstance(value, str):
        return value.encode() + b'\xff'
    if isinstance(value, bool):
        return bytes([value])
    return value.to_bytes(8, 'little')


def hash_fields(*values):
    return sip13(b''.join(map(field, values)))


def folder_hash(path, entries):
    total = sum(hash_fields(*entry) for entry in entries) & MASK
    return hash_fields('documents', path, len(entries), total)


def entry(name, index, folder=False):
    modified = 1_760_000_000_000 + index * 86_413_579
    return name, folder, modified, 0 if folder else 4_194_304 + index * 737_211, modified * 1_000_000, True


def dashed(s, x, y, w, h, r=9, tone='mid'):
    s.path(f'M{x + r} {y}H{x + w - r}Q{x + w} {y} {x + w} {y + r}V{y + h - r}Q{x + w} {y + h} {x + w - r} {y + h}'
           f'H{x + r}Q{x} {y + h} {x} {y + h - r}V{y + r}Q{x} {y} {x + r} {y}Z', tone, width=1.5, dash='4 5')


def bits(s, x, y, value, tone, cell, pitch):
    for index in range(64):
        s.rect(x + index % 16 * pitch, y + index // 16 * pitch, cell, cell, tone if value >> index & 1 else 'well', 2.5)


def fingerprint():
    s = Svg(880, 276, 'One changed file changes the stamp',
            'Each folder hashes the names, sizes and dates of its entries. The folder hashes are combined by XOR. One changed file gives its folder a new hash and the gallery a new stamp.')
    s.rect(0, 0, 880, 276)
    folders = {'/': (3, 5), '/Ink': (1, 6), '/Ink/Old': (0, 5), '/Studies': (0, 8)}
    before, after = 0, 0
    height, pitch, top = 38, 54, 52
    middle = top + 1.5 * pitch + height / 2
    for x, name in ((20, 'Folder'), (122, 'Entries'), (430, 'Hash'), (690, 'Stamp')):
        s.label(x, 32, name)
    for row, (path, (folder_count, file_count)) in enumerate(folders.items()):
        y = top + row * pitch
        entries = [entry(f'{path}{index}', row * 10 + index, index < folder_count) for index in range(folder_count + file_count)]
        before ^= folder_hash(path, entries)
        changed = 2 if path == '/Ink/Old' else None
        if changed is not None:
            name, folder, modified, size, stamp, readable = entries[changed]
            entries[changed] = name, folder, modified + 5_000, size + 4_096, stamp + 5_000_000_000, readable
        value = folder_hash(path, entries)
        after ^= value
        tone = 'mid' if changed is None else 'hot'
        s.text(20, y + 24, path, 15, 'ink')
        for index in range(len(entries)):
            s.rect(122 + index * 32, y + 3, 26, 32, 'hot' if index == changed else 'mid' if index < folder_count else 'pale', 8)
        s.arrow(f'M{122 + len(entries) * 32 + 4} {y + 19}H422', 'ink' if changed is None else 'hot')
        bits(s, 430, y + 1, value, tone, 7, 9.2)
        spread = (row - 1.5) * 6
        edge = 624 - math.sqrt(14 ** 2 - spread ** 2)
        s.path(f'M584 {y + 19}C602 {y + 19} 588 {middle + spread} {edge:.1f} {middle + spread}', 'soft' if changed is None else 'hot')
    s.path(f'M610 {middle}A14 14 0 1 1 638 {middle}A14 14 0 1 1 610 {middle}ZM617 {middle}H631M624 {middle - 7}V{middle + 7}', 'ink')
    s.arrow(f'M644 {middle}H681')
    bits(s, 690, middle - 20, after, 'accent', 8, 10.4)
    s.text(690, middle + 48, 'Last list', 15, 'ink', 600)
    bits(s, 690, middle + 60, before, 'mid', 8, 10.4)
    s.save('gallery-fingerprint.svg')


def answers():
    s = Svg(880, 236, 'What each answer is good for',
            'A complete list allows showing, adding and deleting. A list with a remark allows showing and adding. An unfinished list only allows showing.')
    names = ('Complete', 'With a remark', 'Unfinished')
    actions = ('Show', 'Add a drawing', 'Delete the folder')
    width, gap, count = 280, 20, 8
    for column, name in enumerate(names):
        x = column * (width + gap)
        s.rect(x, 0, width, 236)
        s.label(x + 20, 32, name)
        if column == 1:
            s.dot(x + width - 28, 27, 6, 'hot')
        cell = (width - 40 - (count - 1) * 6) / count
        for index in range(count):
            left = x + 20 + index * (cell + 6)
            if column == 2 and index > 4:
                dashed(s, left, 48, cell, 36, 8)
            else:
                s.rect(left, 48, cell, 36, 'mid', 8)
        for row, action in enumerate(actions):
            y = 104 + row * 38
            if row + column < 3:
                s.rect(x + 20, y, width - 40, 30, 'accent', 11)
                s.text(x + width / 2, y + 20, action, 15, 'on', 600, 'middle')
            else:
                dashed(s, x + 20, y, width - 40, 30, 11)
                s.text(x + width / 2, y + 20, action, 15, 'soft', 400, 'middle')
    s.save('gallery-answers.svg')


def ranges():
    s = Svg(880, 256, 'The parts of a file that are read for a thumbnail',
            'Four files as bars. Of a capy file the manifest, preview and directory are read, of a PSD the header and the embedded picture, of a JPEG the embedded picture, and of a PNG everything.')
    s.rect(0, 0, 880, 256)
    files = (
        ('.capy', (('manifest', 78, 1), ('tiles', 462, 0), ('preview', 84, 1), ('directory', 84, 1))),
        ('PSD', (('header', 66, 1), ('', 40, 0), ('picture', 84, 1), ('layers', 392, 0), ('flat image', 126, 0))),
        ('JPEG', (('', 24, 1), ('picture', 84, 1), ('image data', 608, 0))),
        ('PNG', (('image data', 724, 1),)),
    )
    left, right, gap, height = 112, 860, 8, 40
    for row, (name, parts) in enumerate(files):
        y, x = 24 + row * 56, left
        s.label(20, y + 25, name)
        scale = (right - left - gap * (len(parts) - 1)) / sum(size for _, size, _ in parts)
        for label, size, read in parts:
            width = size * scale
            s.rect(x, y, width, height, 'accent' if read else 'pale', 11)
            s.text(x + width / 2, y + 25, label, 14, 'on' if read else 'soft', 600 if read else 400, 'middle')
            x += width + gap
    s.save('gallery-ranges.svg')


def side_for(count):
    side = LARGEST_SIDE
    while side > 1 and side * side * 4 > TEXTURE_BUDGET // max(count, 1):
        side //= 2
    return side


def fill():
    s = Svg(880, 288, 'Which pictures get a texture',
            'Requested pictures come first, then their neighbors outward until 96 MiB of textures are used, and the rest go to the file cache. The texture size halves whenever the requested pictures would exceed 96 MiB.')
    s.rect(0, 0, 430, 288)
    s.rect(450, 0, 430, 288)
    columns, rows, first_row, shown_rows, pitch, cell = 14, 12, 5, 2, 20, 16
    first, last = first_row * columns, (first_row + shown_rows) * columns - 1
    wanted = last - first + 1
    side = side_for(wanted)
    capacity = TEXTURE_BUDGET // (side * side * 4)
    order = list(range(first, last + 1))
    for distance in range(1, columns * rows):
        order += [index for index in (last + distance, first - distance) if 0 <= index < columns * rows]
    textured = set(order[:capacity])
    for index in range(columns * rows):
        tone = 'accent' if first <= index <= last else 'select' if index in textured else 'pale'
        s.rect(20 + index % columns * pitch, 26 + index // columns * pitch, cell, cell, tone, 5)
    for row, name in ((.5, 'File cache'), (3.5, 'Texture'), (6, 'Requested'), (8.5, 'Texture'), (11.5, 'File cache')):
        s.text(318, 26 + row * pitch + 3, name, 15, 'ink', 600 if name == 'Requested' else 400)
    low, high, left, right, floor, ceiling = 24, 1536, 530, 852, 242, 62
    place = lambda count, mib: (left + (right - left) * math.log(count / low) / math.log(high / low), floor - (floor - ceiling) * mib / 96)
    s.path(f'M{left} {ceiling}H{right}', 'mid', width=1.5, dash='2 6')
    s.path(f'M{left} {floor}H{right}', 'mid', width=1.5)
    s.text(left - 10, ceiling + 5, '96 MiB', 14, 'soft', anchor='end')
    s.text(left - 10, floor + 5, '0', 14, 'soft', anchor='end')
    s.text(left, floor + 24, 'pictures', 14, 'soft')
    counts = sorted({round(low * (high / low) ** (step / 240)) for step in range(241)} | {96, 97, 384, 385, 1536})
    curves = {}
    for count in counts:
        curves.setdefault(side_for(count), []).append(count)
    for side, members in curves.items():
        points = [place(count, count * side * side * 4 / (1 << 20)) for count in members]
        s.path('M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points), 'accent', width=3)
        s.text(points[-1][0], ceiling - 14, f'{side} px', 15, 'ink', 600, 'middle' if side > 128 else 'end')
        s.text(points[-1][0], floor + 24, f'{members[-1]:,}', 14, 'soft', anchor='middle' if side > 128 else 'end')
    s.save('gallery-fill.svg')


def spring(displacement, velocity, seconds):
    slope = velocity + OMEGA * displacement
    decay = math.exp(-OMEGA * seconds)
    return (displacement + slope * seconds) * decay, (velocity - OMEGA * slope * seconds) * decay


def opening(seconds):
    displacement, velocity = spring(-1, 0, seconds + FIRST_FRAME)
    return 1 + displacement, velocity


def picture(s, tile, canvas, progress, tone, width, fill='none', opacity=1):
    x, y, w, h, angle = (a + (b - a) * progress for a, b in zip(tile, canvas))
    corner = 12 * (1 - progress) + 3
    s.add(f'<rect x="{x - w / 2:.1f}" y="{y - h / 2:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{corner:.1f}" '
          f'transform="rotate({angle:.1f} {x:.1f} {y:.1f})" {paint(fill, tone)} stroke-width="{width}" fill-opacity="{opacity}"/>')


def flight():
    s = Svg(880, 316, 'A flight and its reversal',
            'The picture grows from its tile to the canvas, turning on the way, drawn every 33 milliseconds. When Back is pressed on the way, progress continues at its current speed, turns and returns to the tile.')
    s.rect(0, 0, 500, 316)
    s.rect(520, 0, 360, 316)
    tile, canvas = (70, 242, 80, 60, 0), (312, 156, 268, 201, -14)
    picture(s, tile, canvas, 0, 'accent', 2.5, 'select')
    for frame in range(1, 12):
        picture(s, tile, canvas, opening(frame / 30)[0], 'mid', 1.5)
    picture(s, tile, canvas, 1, 'accent', 2.5)
    left, right, floor, ceiling, pressed, span = 598, 856, 262, 44, .075, .42
    place = lambda seconds, progress: f'{left + (right - left) * seconds / span:.1f} {floor - (floor - ceiling) * progress:.1f}'
    for level, name in ((floor, 'Tile'), (ceiling, 'Canvas')):
        s.path(f'M{left} {level}H{right}', 'mid', width=1.5, dash='2 6')
        s.text(left - 10, level + 5, name, 14, 'soft', anchor='end')
    times = [span * step / 160 for step in range(161)]
    s.path('M' + 'L'.join(place(t, opening(t)[0]) for t in times), 'mid', width=2, dash='5 6')
    turn, speed = opening(pressed)
    before = [place(t, opening(t)[0]) for t in times if t < pressed] + [place(pressed, turn)]
    after = [place(pressed + t, min(1, max(0, spring(turn, speed, t)[0]))) for t in times if pressed + t <= span]
    s.path('M' + 'L'.join(before + after), 'accent', width=3)
    x, y = map(float, place(pressed, turn).split())
    s.dot(x, y, 6, 'hot')
    s.text(x - 12, y - 8, 'Back', 15, 'ink', 600, 'end')
    s.text((left + right) / 2, 296, f'{span * 1000:.0f} ms', 14, 'soft', anchor='middle')
    s.save('gallery-flight.svg')


for draw in (fingerprint, answers, ranges, fill, flight):
    draw()

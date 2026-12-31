import json
import random
import zlib
from kit import Svg

FIXED_GROUP, GROUP_LIMIT, BOUNDARY = 64, 64, 8


def outline(s, x, y, w, h, r=9, tone='mid'):
    s.path(f'M{x + r} {y}H{x + w - r}Q{x + w} {y} {x + w} {y + r}V{y + h - r}Q{x + w} {y + h} {x + w - r} {y + h}'
           f'H{x + r}Q{x} {y + h} {x} {y + h - r}V{y + r}Q{x} {y} {x + r} {y}Z', tone, width=1.5, dash='4 5')


def commit():
    s = Svg(880, 330, 'Four crash points of one checkpoint',
            'Packs, then the generation file, then one of two head slots are written. After a crash at any point one head slot is valid and leads to complete data.')
    s.rect(0, 0, 880, 330)
    rows = {'Packs': 62, 'Generations': 132, 'Head slots': 202, 'Opens': 278}
    for name, y in rows.items():
        s.label(20, y + (25 if name != 'Opens' else 18), name)
    for y in (rows['Packs'], rows['Generations']):
        s.arrow(f'M30 {y + 38}V{y + 62}')
        s.text(42, y + 54, 'sync', 14, 'soft')
    columns = (('Cut in packs', 150), ('Cut in generation', 332), ('Cut in head', 514), ('Complete', 696))
    height = 38
    for stage, (name, x) in enumerate(columns):
        s.text(x, 38, name, 15, 'ink', 600)
        done = stage == 3
        y = rows['Packs']
        s.rect(x, y, 78, height, 'accent', 9)
        for part in range(3):
            left = x + 82 + part * 27
            if stage == 0 and part:
                outline(s, left, y, 23, height, 7)
            else:
                s.rect(left, y, 23, height, 'accent' if done else 'hot', 7)
        y = rows['Generations']
        if done:
            outline(s, x, y, 50, height)
        else:
            s.rect(x, y, 50, height, 'pale', 9)
            s.text(x + 25, y + 25, '41', 15, 'ink', 600, 'middle')
        s.rect(x + 54, y, 50, height, 'pale' if done else 'accent', 9)
        s.text(x + 79, y + 25, '42', 15, 'ink' if done else 'on', 600, 'middle')
        if stage == 0:
            outline(s, x + 108, y, 50, height)
        elif stage == 1:
            s.rect(x + 108, y, 24, height, 'hot', 8)
            outline(s, x + 136, y, 22, height, 8)
        else:
            s.rect(x + 108, y, 50, height, 'accent' if done else 'hot', 9)
            s.text(x + 133, y + 25, '43', 15, 'on', 600, 'middle')
        y = rows['Head slots']
        s.rect(x, y, 77, height, 'pale' if done else 'accent', 9)
        s.text(x + 38.5, y + 25, '42', 15, 'ink' if done else 'on', 600, 'middle')
        if stage == 2:
            s.rect(x + 81, y, 34, height, 'hot', 9)
            outline(s, x + 119, y, 39, height)
        else:
            s.rect(x + 81, y, 77, height, 'accent' if done else 'pale', 9)
            s.text(x + 119.5, y + 25, '43' if done else '41', 15, 'on' if done else 'ink', 600, 'middle')
        s.badge(x, rows['Opens'], 158, '43' if done else '42', 'select')
    s.save('saving-commit.svg')


def capture():
    s = Svg(880, 262, 'Checkpoints between strokes',
            'A capture is taken between strokes. The store worker waits for the readback of the first stroke while the second is drawn, and the second stroke goes into the next checkpoint.')
    s.rect(0, 0, 880, 262)
    lanes = {'Pen': 58, 'Readback': 122, 'Store': 186}
    height, left, right = 38, 130, 856
    for name, y in lanes.items():
        s.label(20, y + 24, name)
        s.path(f'M{left} {y + height / 2}H{right}', 'pale', width=2)
    first, second = 'hot', 'accent'
    s.rect(left + 6, lanes['Pen'], 126, height, first, 11)
    s.rect(336, lanes['Pen'], 294, height, second, 11)
    s.rect(284, lanes['Readback'], 108, height, first, 11)
    s.rect(656, lanes['Readback'], 94, height, second, 11)
    captures = (273, 645)
    for x in captures:
        s.path(f'M{x} 48V{lanes["Store"] + height + 8}', 'ink', width=2, dash='2 6')
        s.text(x, 34, 'capture', 14, 'soft', anchor='middle')
    for x, end, stop, tone in ((captures[0], 392, 596, first), (captures[1], 750, 852, second)):
        s.rect(x + 11, lanes['Store'] + 8, end - x - 15, height - 16, 'card', 4)
        outline(s, x + 11, lanes['Store'], end - x - 15, height, 11)
        s.text((x + end + 7) / 2, lanes['Store'] + 24, 'wait', 14, 'soft', anchor='middle')
        s.rect(end, lanes['Store'], stop - end, height, tone, 11)
        s.text((end + stop) / 2, lanes['Store'] + 24, 'write', 14, 'on', 600, 'middle')
        s.arrow(f'M{end - 10} {lanes["Readback"] + height + 4}V{lanes["Store"] - 5}')
    s.save('saving-capture.svg')


def tile_list(seed):
    source = random.Random(seed)
    layer = [(x, y) for x in range(12) for y in range(8)]
    return [entry(x, y, source) for x, y in layer]


def entry(x, y, source):
    return json.dumps({'coordinate': [x, y], 'plane': 'color', 'resource': {'ref': f'{source.getrandbits(128):032x}'}}, separators=(',', ':'))


def fixed_groups(entries):
    return [entries[start:start + FIXED_GROUP] for start in range(0, len(entries), FIXED_GROUP)]


def content_groups(entries):
    groups, group = [], []
    for value in entries:
        group.append(value)
        if zlib.crc32(value.encode()) % BOUNDARY == 0 or len(group) == GROUP_LIMIT:
            groups.append(group)
            group = []
    return groups + [group] if group else groups


def strip(s, x, y, width, groups, known, inserted):
    count, gap = sum(map(len, groups)), 7
    pitch = (width - gap * (len(groups) - 1)) / count
    for group in groups:
        fresh = tuple(group) not in known
        for value in group:
            s.rect(x, y, pitch - 1.6, 34, 'accent' if value == inserted else 'hot' if fresh else 'mid', 2.6)
            x += pitch
        x += gap


def history():
    before = [value for index, value in enumerate(tile_list(19)) if index != 27]
    inserted = entry(3, 3, random.Random(77))
    after = before[:27] + [inserted] + before[27:]
    s = Svg(880, 356, 'One added tile in two groupings',
            'With groups of a fixed 64 entries, one added tile shifts and rewrites every group after it. With boundaries chosen by CRC-32, only the group around the new tile is rewritten.')
    for y, name, grouping in ((0, 'Every 64 entries', fixed_groups), (186, 'CRC-32 mod 8 = 0', content_groups)):
        s.rect(0, y, 880, 170)
        s.head(20, y + 34, name)
        known = {tuple(group) for group in grouping(before)}
        strip(s, 20, y + 58, 840, grouping(before), known, inserted)
        strip(s, 20, y + 108, 840, grouping(after), known, inserted)
        rewritten = [len(group) for group in grouping(after) if tuple(group) not in known]
        print(name, 'groups', [len(group) for group in grouping(after)], 'rewritten', rewritten)
    s.save('saving-history.svg')


def revisions():
    base = {(x, y): 0 for x in range(4) for y in range(4)}
    first = base | {(0, 2): 1, (1, 1): 1, (1, 2): 1, (2, 1): 1}
    second = first | {(2, 1): 2, (2, 2): 2, (3, 2): 2}
    return base, first, second


def undo():
    s = Svg(880, 214, 'Undo swaps two maps',
            'The layer holds one tile map and the undo stack holds earlier ones. Undo exchanges them, the displaced map becomes the redo step, and only tiles that differ are loaded.')
    base, first, second = revisions()
    pitch, cell, tones = 21, 18, {0: 'pale', 1: 'warm', 2: 'hot'}
    slots = (20, 116, 212, 308)

    def draw(x, y, tiles, displaced=None):
        for (column, row), stroke in tiles.items():
            left, top = x + column * pitch, y + row * pitch
            changed = displaced and displaced[column, row] != stroke
            s.rect(left, top, cell, cell, tones[stroke], 5, *(('accent', 3) if changed else ()))

    for origin, name, maps in ((0, 'Before', (base, first, second, None)), (452, 'After undo', (base, second, first, None))):
        s.rect(origin, 0, 428, 214)
        s.head(origin + 20, 34, name)
    top = 66
    for origin, held in ((0, {0: base, 1: first, 2: second}), (452, {0: base, 2: first, 3: second})):
        s.rect(origin + slots[2] - 8, top - 8, 97, 97, 'select', 14)
        for index, x in enumerate(slots):
            if index in held:
                draw(origin + x, top, held[index], second if origin and index == 2 else None)
            else:
                outline(s, origin + x, top, 81, 81, 12)
        for index, name in ((0, 'Undo'), (2, 'Layer'), (3, 'Redo')):
            s.text(origin + slots[index], 188, name, 15, 'ink', 600)
    s.save('saving-undo.svg')


def package():
    s = Svg(880, 250, 'What opening a package reads',
            'The members of a package in file order. Opening reads the directory at the end, the type, the manifest and the preview, and leaves the tiles in the file. A manifest record gives the offset and length of one tile inside the pack.')
    s.rect(0, 0, 880, 250)
    y, height = 128, 50
    members = (('mimetype', 20, 34, 'accent'), ('manifest.json', 58, 112, 'accent'), ('data/tiles-1.bin', 174, 480, None),
               ('preview.png', 658, 104, 'accent'), ('directory', 766, 94, 'accent'))
    sizes = random.Random(11)
    widths = [sizes.uniform(8, 30) for _ in range(22)]
    scale = (480 - 2 * (len(widths) - 1)) / sum(widths)
    chosen = 13
    for name, x, width, tone in members:
        middle = x + width / 2
        if name == 'mimetype':
            s.text(x, y + height + 28, name, 14, 'soft')
        elif name == 'manifest.json':
            s.text(x + 34, y + height + 50, name, 14, 'soft')
            s.path(f'M{middle} {y + height + 8}V{y + height + 34}', 'mid', width=1.5)
        else:
            s.text(middle, y + height + 28, name, 14, 'soft', anchor='middle')
        if tone:
            s.rect(x, y, width, height, tone, 9)
            continue
        left = x
        for index, value in enumerate(widths):
            s.rect(left, y, value * scale, height, 'hot' if index == chosen else 'pale', 6)
            if index == chosen:
                target = left + value * scale / 2
            left += value * scale + 2
    s.path(f'M114 {y - 6}V66Q114 48 132 48H{target - 18}Q{target} 48 {target} 66V{y - 8}', 'hot', end='hot')
    s.text((114 + target) / 2, 36, 'offset, bytes, crc32', 15, 'ink', 600, 'middle')
    s.save('saving-package.svg')


commit()
capture()
history()
undo()
package()

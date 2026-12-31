import math
from pathlib import Path

import numpy as np

OUT = Path(__file__).parent
FONT = "'Adwaita Sans',-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans',Helvetica,Arial,sans-serif"
PAD, CARD, FRAME, CORNER = 24, 18, 28, .2168
THEMES = {
    'light': dict(frame='#ededed', card='#fafafa', well='#dedede', ink='#2e2e32', soft='#64646b', accent='#2468bd', select='#c0d7f6',
                  hot='#ed5b00', warm='#fbd3b8', mid='#a3a3aa', pale='#d6d6d9', paper='#ffffff', graphite='#2e2e32', on='#ffffff'),
    'dark': dict(frame='#333333', card='#414141', well='#525252', ink='#fafafb', soft='#b9b9bf', accent='#3584e4', select='#40546e',
                 hot='#ed5b00', warm='#6e4a35', mid='#8c8c93', pale='#5c5c60', paper='#fafafa', graphite='#2e2e32', on='#ffffff'),
}
ARTWORK = (('#0b1026', 74), ('#1d3f8f', 48), ('#0a0a12', 54), ('#0e5a5e', 44), ('#2aa198', 24), ('#ffd23f', 62), ('#fff1b8', 36), ('#ff9f68', 40), ('#ff8fc0', 52),
           ('#5a1230', 48), ('#120b18', 58), ('#33206e', 36), ('#7cc7ff', 58), ('#ffffff', 62))
GLASS = dict(ink=.985383, side=-1, floor=.32, headroom=0, cut=0, step=0, gap=.40)
ALT = {
    'memory': ('Tiled memory model', 'A gigapixel image is split into tiles. Tiles on screen are in VRAM, nearby and recent tiles are compressed in RAM, '
               'and the rest of the image and its undo history are on disk. Edits move down to disk and tiles coming into view move up. '
               'Undo stores only the tiles each stroke changed. A discrete GPU has separate VRAM and RAM budgets; unified memory has one budget.'),
    'pipeline': ('Fused shader pipeline', 'Pen samples become brush dabs on the CPU. On the GPU a brush shader paints the touched tiles, '
                 'a layer shader blends them between cached images of the layers above and below, and one pass draws the canvas, glass and interface. '
                 'Four filters run as one shader that writes the image once. '
                 'Pencil strokes finish 156, 311 and 381 updates per second on a budget, a mid-range and a high-end tablet.'),
    'brush': ('Brush engine', 'Dry contact in three steps. Touch: contact C grows as pressure p passes a threshold T made of tip profile R and paper depth d. '
              'Sweep: contact and pigment load L are integrated along the path under the tip into exposure E. '
              'Build up: exposure adds to dose D, and opacity is one minus the exponential of minus the dose. '
              'A sample stroke goes from grainy to solid as pressure rises. '
              'Watercolor: the brush pushes the water flow grid and exchanges paint with the paper grid; the paper sends its water depth, the flow moves water and paint, '
              'and the result is drawn into the layer. The flow solves momentum with gravity, viscosity, friction and the push of the brush; the paper uses a lattice Boltzmann step.'),
    'ctk': ('ctk interface toolkit', 'Input goes to interface components or to the canvas engine. Artwork, its cached blur, contrast glass '
            'and controls meet in one final render pass. White text gets lost on plain blur over bright artwork. Contrast glass leaves dark areas as they are and tones bright areas down until the text reads. '
            'Shells cover Linux, Windows, macOS, iOS, Android and the web.'),
}


def rounded(points, radius):
    parts = []
    for index, (x, y) in enumerate(points):
        ends = []
        for other in (points[index - 1], points[(index + 1) % len(points)]):
            dx, dy = other[0] - x, other[1] - y
            length = math.hypot(dx, dy)
            reach = min(radius, length / 2) / length
            ends.append((x + dx * reach, y + dy * reach, x + dx * reach * CORNER, y + dy * reach * CORNER))
        (ax, ay, bx, by), (dx, dy, cx, cy) = ends
        parts.append(f'{"L" if parts else "M"}{ax:.4g} {ay:.4g}C{bx:.4g} {by:.4g} {cx:.4g} {cy:.4g} {dx:.4g} {dy:.4g}')
    return ''.join(parts) + 'Z'


def box(x, y, w, h):
    return (x, y), (x + w, y), (x + w, y + h), (x, y + h)


def cubic(p, t):
    u = 1 - t
    return tuple(u**3 * a + 3 * u * u * t * b + 3 * u * t * t * c + t**3 * d for a, b, c, d in zip(*p))


class Svg:
    def __init__(self, theme, width, height, title, text):
        self.c = THEMES[theme]
        self.size, self.title, self.text_alt, self.parts, self.defs = (width, height), title, text, [], []
        for name in ('ink', 'hot', 'accent'):
            self.defs.append(f'<marker id="{name}" viewBox="0 0 10 10" refX="7.5" refY="5" markerWidth="10" markerHeight="10" '
                             f'markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M3.5 1L7.5 5L3.5 9" fill="none" '
                             f'stroke="{self.c["soft" if name == "ink" else name]}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></marker>')

    def add(self, part):
        self.parts.append(part)

    def color(self, name):
        return self.c.get(name, name)

    def shape(self, points, fill, radius=CARD, stroke='none', width=1.5, opacity=1):
        extra = f' stroke="{self.color(stroke)}" stroke-width="{width}"' if stroke != 'none' else ''
        extra += f' fill-opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<path d="{rounded(points, radius)}" fill="{self.color(fill)}"{extra}/>')

    def rect(self, x, y, w, h, fill='card', r=CARD, stroke='none', width=1.5):
        self.shape(box(x, y, w, h), fill, min(r, w / 2, h / 2), stroke, width)

    def path(self, d, stroke='soft', fill='none', width=2, dash=None, end=None, opacity=1):
        extra = f' stroke-dasharray="{dash}"' if dash else ''
        extra += f' marker-end="url(#{end})"' if end else ''
        extra += f' opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<path d="{d}" fill="{self.color(fill)}" stroke="{self.color(stroke)}" stroke-width="{width}" '
                 f'stroke-linecap="round" stroke-linejoin="round"{extra}/>')

    def dot(self, x, y, r, fill, opacity=1):
        extra = f' fill-opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}" fill="{self.color(fill)}"{extra}/>')

    def arrow(self, d, tone='ink'):
        self.path(d, {'ink': 'soft'}.get(tone, tone), end=tone)

    def text(self, x, y, value, size=14, fill='soft', weight=400, anchor='start', gap=5):
        for index, line in enumerate(value.split('\n')):
            self.add(f'<text x="{x:g}" y="{y + index * (size + gap):g}" font-size="{size}" font-weight="{weight}" '
                     f'fill="{self.color(fill)}" text-anchor="{anchor}">{line}</text>')

    def head(self, x, y, value, more=None):
        extra = f'<tspan dx="10" font-size="14" font-weight="400" fill="{self.c["soft"]}">{more}</tspan>' if more else ''
        self.text(x, y, value + extra, 17, 'ink', 700)

    def label(self, x, y, value, anchor='start'):
        self.text(x, y, value, 15, 'ink', 600, anchor)

    def badge(self, x, y, w, value, tone='well', ink='ink'):
        self.rect(x, y, w, 26, tone, 13)
        self.text(x + w / 2, y + 18, value, 14, ink, 700, 'middle')

    def math(self, x, y, value, size=16, anchor='start'):
        parts = value.replace('_{', '<tspan dy="4" font-size="11">').replace('}', '</tspan><tspan dy="-4">\u200b</tspan>').split('*')
        self.text(x, y, ''.join(f'<tspan font-style="italic">{part}</tspan>' if index % 2 else part for index, part in enumerate(parts)), size, 'ink', 400, anchor)

    def save(self, name):
        w, h = self.size
        body = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{-PAD} {-PAD} {w + 2 * PAD} {h + 2 * PAD}" width="{w + 2 * PAD}" height="{h + 2 * PAD}" '
                f'role="img" aria-labelledby="t d" font-family="{FONT}"><title id="t">{self.title}</title><desc id="d">{self.text_alt}</desc>'
                f'<defs>{"".join(self.defs)}</defs><path d="{rounded(box(-PAD, -PAD, w + 2 * PAD, h + 2 * PAD), FRAME)}" fill="{self.c["frame"]}"/>'
                f'{"".join(self.parts)}</svg>\n')
        (OUT / name).write_text(body)


def memory(theme):
    s = Svg(theme, 880, 486, *ALT['memory'])
    s.rect(0, 0, 424, 286)
    s.head(20, 33, 'Gigapixel image')
    cell, left, top = 24, 20, 50
    for row in range(9):
        for col in range(16):
            if 6 <= col < 10 and 3 <= row < 6:
                tone = 'hot' if (col, row) == (8, 4) else 'accent'
            elif 3 <= col < 12 and 2 <= row < 7 and (col, row) not in ((3, 2), (11, 2), (3, 6), (11, 6)):
                tone = 'mid'
            else:
                tone = 'pale'
            s.rect(left + col * cell + 1, top + row * cell + 1, cell - 2, cell - 2, tone, 6)
    s.rect(left + 6 * cell - 3, top + 3 * cell - 3, 4 * cell + 6, 3 * cell + 6, 'none', 9, 'ink', 2.5)
    s.rect(left + 8 * cell - 34, top + 3 * cell - 32, 68, 26, 'ink', 13)
    s.text(left + 8 * cell, top + 3 * cell - 14, 'Screen', 14, 'card', 600, 'middle')

    for y, w, tone, title, words in ((0, 252, 'accent', 'VRAM', 'tiles on screen'),
                                     (110, 340, 'mid', 'RAM', 'nearby and recent tiles, compressed'),
                                     (220, 432, 'pale', 'Disk', 'the rest of the image, and undo history')):
        s.rect(448, y, w, 66)
        s.rect(464, y + 17, 32, 32, tone, 9)
        s.label(512, y + 28, title)
        s.text(512, y + 48, words)
    for y in (66, 176):
        s.arrow(f'M480 {y + 8}V{y + 35}', 'hot')
        s.text(494, y + 27, 'edits', fill='ink')
        s.arrow(f'M570 {y + 36}V{y + 9}', 'accent')
        s.text(584, y + 27, 'tiles coming into view', fill='ink')

    s.rect(0, 310, 424, 176)
    s.head(20, 343, 'Undo stores only what changed')
    changed = ((), ((1, 1), (2, 1)), ((3, 1), (3, 2), (2, 2)))
    for index, (title, words) in enumerate((('Painting', '15 tiles'), ('Stroke 1', '+2 tiles'), ('Stroke 2', '+3 tiles'))):
        x0 = 20 + index * 136
        for row in range(3):
            for col in range(5):
                tone = 'hot' if (col, row) in changed[index] else 'pale' if index else 'mid'
                s.rect(x0 + col * 22, 360 + row * 22, 20, 20, tone, 6)
        s.label(x0, 446, title)
        s.text(x0, 465, words)

    s.rect(448, 310, 432, 176)
    s.head(468, 343, 'One design for both kinds of memory')
    s.label(468, 382, 'Discrete GPU')
    s.label(468, 426, 'Unified memory')
    for x, y, w, words in ((594, 360, 129, 'VRAM budget'), (731, 360, 129, 'RAM budget'), (594, 404, 266, 'one budget, shared with the GPU')):
        s.rect(x, y, w, 34, 'well', 17)
        s.text(x + w / 2, y + 22, words, fill='ink', anchor='middle')
    s.text(468, 465, 'Budgets adjust to free memory')
    s.save(f'memory-{theme}.svg')


def pipeline(theme):
    s = Svg(theme, 880, 622, *ALT['pipeline'])
    s.rect(0, 0, 240, 250)
    s.rect(322, 0, 558, 250)
    s.badge(16, 14, 52, 'CPU')
    s.badge(338, 14, 52, 'GPU', 'accent', 'on')
    curve = ((22, 160), (44, 76), (74, 186), (106, 92))
    s.path('M22 160C44 76 74 186 106 92', 'mid')
    for step in range(8):
        s.dot(*cubic(curve, step / 7), 4, 'ink')
    s.path('M108 86Q114 70 124 60', 'mid', dash='1 5')
    s.label(20, 206, 'Pen samples')
    s.text(20, 226, 'smooth, predict')
    for row in range(6):
        s.rect(152, 64 + row * 18, 66, 13, 'mid', 6.5)
    s.arrow('M120 122H142')
    s.label(150, 206, 'Dabs')
    s.text(150, 226, 'size, angle')
    s.arrow('M250 122H312')
    s.text(281, 88, 'brush\ndabs', fill='ink', anchor='middle')

    touched = {(0, 3), (0, 2), (1, 2), (1, 1), (2, 1), (2, 2), (3, 1), (3, 0)}
    gx, gy, cell = 342, 56, 32
    for row in range(4):
        for col in range(4):
            s.rect(gx + col * cell + 1, gy + row * cell + 1, cell - 2, cell - 2, 'warm' if (col, row) in touched else 'pale', 8)
    stroke = ((gx + 12, gy + 114), (gx + 36, gy + 16), (gx + 80, gy + 92), (gx + 116, gy + 14))
    for step in range(41):
        s.dot(*cubic(stroke, step / 40), 3 + 5 * math.sin(math.pi * step / 40), 'hot')
    s.arrow('M452 50V44Q452 34 442 34H420Q410 34 410 44V49', 'hot')
    s.text(462, 45, 'brush picks up wet paint', fill='ink')
    s.label(342, 206, 'Brush shader')
    s.text(342, 226, 'touched tiles only')
    s.arrow('M480 122H538', 'hot')
    s.text(509, 88, 'changed\ntiles', fill='ink', anchor='middle')

    def sheet(x, y, w, fill, radius=9):
        s.shape(((x + 26, y), (x + w, y), (x + w - 26, y + 36), (x, y + 36)), fill, radius)
    sheet(548, 148, 136, 'select')
    sheet(548, 103, 136, 'warm')
    for x in (589, 618):
        s.shape(((x + 12, 112), (x + 38, 112), (x + 25, 130), (x - 1, 130)), 'hot', 5)
    sheet(548, 58, 136, 'select')
    for y, words in ((81, 'above'), (171, 'below')):
        s.text(616, y, words, fill='ink', weight=600, anchor='middle')
    s.label(548, 206, 'Layer shader')
    s.text(548, 226, 'active layer redrawn')
    s.arrow('M690 122H744', 'hot')
    s.text(717, 88, 'changed\ntiles', fill='ink', anchor='middle')

    s.rect(754, 66, 106, 108, 'frame', 14)
    s.rect(760, 72, 94, 96, 'paper', 9)
    small = ((769, 154), (780, 88), (800, 142), (820, 86))
    for step in range(31):
        s.dot(*cubic(small, step / 30), 2 + 3 * math.sin(math.pi * step / 30), 'hot')
    s.rect(828, 78, 20, 84, 'select', 7)
    for row in range(5):
        s.rect(832, 84 + row * 15, 12, 10, 'accent', 5)
    s.label(754, 206, 'Screen pass')
    s.text(754, 226, 'canvas, glass, UI')

    names = ('Levels', 'Curves', 'Color Balance', 'Gradient Map')

    def image(x, y, tone):
        s.rect(x, y, 28, 28, 'warm' if tone == 'hot' else 'pale', 8)
        s.path(f'M{x + 6} {y + 21}L{x + 11} {y + 12}L{x + 16} {y + 18}L{x + 18.5} {y + 15}L{x + 22} {y + 21}Z', tone, tone, 1.5)
    s.rect(0, 270, 880, 128)
    s.label(20, 306, 'Without fusion')
    s.text(20, 325, 'image written 4 times')
    s.label(20, 358, 'Fused filters')
    s.text(20, 377, 'one shader, one write')
    for index, name in enumerate(names):
        x = 176 + index * 174
        s.rect(x, 294, 108, 34, 'well', 17)
        s.text(x + 54, 316, name, fill='ink', anchor='middle')
        s.arrow(f'M{x + 113} 311H{x + 124}')
        image(x + 129, 297, 'soft')
        if index < 3:
            s.arrow(f'M{x + 160} 311H{x + 170}')
    s.rect(176, 346, 630, 34, 'accent', 17)
    for index, name in enumerate(names):
        s.text(176 + index * 174 + 54, 368, name, fill='on', weight=600, anchor='middle')
        if index < 3:
            s.text(176 + index * 174 + 141, 368, '+', 15, 'on', 600, 'middle')
    s.arrow('M811 363H822', 'hot')
    image(827, 349, 'hot')

    s.rect(0, 418, 880, 204)
    left, scale = 210, 1.5
    s.head(20, 451, 'Finished pencil updates per second')
    s.text(left + 120 * scale, 477, '120', fill='ink', weight=600, anchor='middle')
    for row, (name, value) in enumerate((('Budget tablet, 12 MP', 156), ('Mid-range tablet, 24 MP', 311), ('High-end tablet, 60 MP', 381))):
        y, w = 488 + row * 32, value * scale
        s.text(20, y + 16, name, fill='ink')
        s.rect(left, y, w, 22, 'accent', 11)
        s.label(left + w + 10, y + 16, str(value))
    s.path(f'M{left + 120 * scale:g} 484V578', 'ink', width=1.5, dash='1 5')
    s.text(20, 604, 'TCL TAB 11 Gen 2, Wacom MovinkPad 11, Wacom MovinkPad Pro 14. 9 px Pencil over a photo at 25% zoom.', 13)
    s.save(f'pipeline-{theme}.svg')


def decode(v):
    v /= 255
    return v / 12.92 if v <= .04045 else ((v + .055) / 1.055) ** 2.4


def encode(v):
    v = min(max(v, 0), 1)
    return round(255 * (12.92 * v if v <= .0031308 else 1.055 * v ** (1 / 2.4) - .055))


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def oklab(rgb):
    roots = [max(dot(rgb, row), 0) ** (1 / 3) for row in (
        (.4122214708, .5363325363, .0514459929), (.2119034982, .6806995451, .1073969566), (.0883024619, .2817188376, .6299787005))]
    return [dot(roots, row) for row in ((.2104542553, .7936177850, -.0040720468), (1.9779984951, -2.4285922050, .4505937099),
                                        (.0259040371, .7827717662, -.8086757660))]


def linear(l, a, b):
    lms = [v**3 for v in (l + .3963377774 * a + .2158037573 * b, l - .1055613458 * a - .0638541728 * b,
                          l - .0894841775 * a - 1.2914855480 * b)]
    return [dot(lms, row) for row in ((4.0767416621, -3.3077115913, .2309699292), (-1.2684380046, 2.6097574011, -.3413193965),
                                      (-.0041960863, -.7034186147, 1.7076147010))]


def contrast_glass(rgb, ink, side, floor, headroom, cut, step, gap, falloff=.6):
    base, a, b = oklab(rgb)
    limit = (1 - ink if side > 0 else ink) - headroom
    lightness = ink + side * min(max(max(side * (base - ink), gap) + step, floor), limit)
    ratio = lightness / max(base, 1e-4)
    keep = min(min(max(1 - abs(lightness - base) / falloff, 0), 1), 1 - cut) * min(ratio, 1.5) * min(.5 + .5 * ratio, 1)
    grey = lightness**3
    reach = [v - grey for v in linear(lightness, a * keep, b * keep)]
    fit = min((1 - grey) / max(v, 1e-6) if v > 0 else grey / max(-v, 1e-6) for v in reach)
    over = max(1 - .8 * fit, 0)
    return [grey + v * (1 - over * over / (over + .15 * fit)) if over else grey + v for v in reach]


def ctk(theme):
    s = Svg(theme, 880, 690, *ALT['ctk'])
    s.rect(392, 0, 488, 380)
    s.head(412, 33, 'Combined in one GPU render pass')

    def part(x, y, w, h, title, words):
        s.rect(x, y, w, h)
        s.label(x + 16, y + 28, title)
        s.text(x + 16, y + 48, words)
    part(0, 163, 122, 84, 'Input router', 'pen, touch,\nmouse, keys')
    part(182, 54, 166, 66, 'Interface', 'layout, text, motion')
    part(182, 294, 166, 66, 'Canvas engine', 'brushes, layers')
    s.arrow('M61 155V101Q61 87 75 87H174')
    s.text(76, 76, 'taps, drags', fill='ink')
    s.arrow('M61 255V313Q61 327 75 327H174')
    s.text(76, 316, 'strokes, zoom', fill='ink')
    s.arrow('M356 87H438')
    s.arrow('M356 327H438')

    def corners(y):
        return (478, y), (692, y), (632, y + 58), (418, y + 58)

    def art(y, blur):
        s.shape(corners(y), 'paper', 14)
        s.defs.append('<filter id="blur" x="-30%" y="-60%" width="160%" height="220%"><feGaussianBlur stdDeviation="7 4"/></filter>' if blur else '')
        s.defs.append(f'<clipPath id="plane{y}"><path d="{rounded(corners(y), 14)}"/></clipPath>')
        extra = ' filter="url(#blur)"' if blur else ''
        s.add(f'<g clip-path="url(#plane{y})"><g{extra}><ellipse cx="522" cy="{y + 27}" rx="46" ry="17" fill="{s.c["hot"]}"/>'
              f'<ellipse cx="606" cy="{y + 33}" rx="42" ry="15" fill="{s.c["accent"]}"/>'
              f'<path d="M454 {y + 45}C522 {y + 8} 572 {y + 66} 662 {y + 11}" fill="none" stroke="{s.c["graphite"]}" stroke-width="5" stroke-linecap="round"/></g></g>')

    rows = ((56, 'Controls and text', 'only changes redrawn'), (136, 'Contrast glass', 'keeps text readable'),
            (216, 'Blurred artwork', 'reused while panning'), (296, 'Artwork', 'the tiles on screen'))
    for y, title, words in reversed(rows):
        if title in ('Artwork', 'Blurred artwork'):
            art(y, title == 'Blurred artwork')
        else:
            s.shape(corners(y), 'well', 14, opacity=.55)
        if title == 'Contrast glass':
            s.shape(((598, y + 7), (672, y + 7), (628, y + 51), (554, y + 51)), 'select', 10)
        elif title == 'Controls and text':
            for line, w in enumerate((44, 52, 36)):
                s.path(f'M{600 - line * 12} {y + 17 + line * 12}h{w}', 'accent' if line == 0 else 'ink', width=5)
        s.label(714, y + 25, title)
        s.text(714, y + 45, words)
    s.arrow('M555 290V280', 'accent')
    s.arrow('M555 210V200', 'accent')

    left, width, tall, inset = 168, 696, 62, 9
    colors = np.array([[decode(int(tone[k:k + 2], 16)) for k in (1, 3, 5)] for tone, _ in ARTWORK])
    edges = np.cumsum([0] + [w for _, w in ARTWORK])
    pixels = colors[np.searchsorted(edges, np.arange(width) + .5) - 1]
    kernel = np.exp(-.5 * (np.arange(-48, 49) / 15) ** 2)
    padded = np.pad(pixels, ((48, 48), (0, 0)), 'edge')
    blurred = np.stack([np.convolve(padded[:, k], kernel / kernel.sum(), 'valid') for k in range(3)], 1)
    for name, change in (('raw', list), ('glass', lambda rgb: contrast_glass(rgb, **GLASS))):
        stops = []
        for at in range(inset, width - inset + 1, 6):
            tone = ','.join(str(encode(v)) for v in change(blurred[min(at, width - 1)]))
            stops.append(f'<stop offset="{(at - inset) / (width - 2 * inset):.4f}" stop-color="rgb({tone})"/>')
        s.defs.append(f'<linearGradient id="{name}">{"".join(stops)}</linearGradient>')
    s.rect(0, 400, 880, 172)
    for y, name, title, words in ((417, 'raw', 'Plain blur', 'text gets lost'), (493, 'glass', 'Contrast glass', 'only bright areas\ntoned down')):
        s.label(20, y + (29 if name == 'raw' else 19), title)
        s.text(20, y + (48 if name == 'raw' else 38), words)
        s.defs.append(f'<clipPath id="art{name}"><path d="{rounded(box(left, y, width, tall), 15)}"/></clipPath>')
        blocks = ''.join(f'<path d="M{left + edges[k]} {y}h{w + (1 if k < len(ARTWORK) - 1 else 0)}v{tall}h-{w + (1 if k < len(ARTWORK) - 1 else 0)}z" fill="{tone}"/>' for k, (tone, w) in enumerate(ARTWORK))
        s.add(f'<g clip-path="url(#art{name})">{blocks}</g>')
        s.rect(left + inset, y + inset, width - 2 * inset, tall - 2 * inset, f'url(#{name})', 14)
        for index, word in enumerate(('Layers', 'Brushes', 'Opacity', 'Curves', 'Masks', 'Color', 'Paper', 'Levels')):
            s.text(left + inset + 84.75 * (index + .5), y + 36, word, 15, '#fafafb', 600, 'middle')

    shells = (('Linux', 'Wayland, Vulkan'), ('Windows', 'Win32, Direct3D 12'), ('macOS, iOS', 'AppKit, UIKit, Metal'),
              ('Android', 'Vulkan'), ('Web', 'WebGPU'))
    s.head(4, 608, 'One codebase')
    for index, (title, words) in enumerate(shells):
        part(index * 178, 624, 168, 66, title, words)
    s.save(f'ctk-{theme}.svg')


def smooth(x):
    x = np.clip(x, 0, 1)
    return x * x * (3 - 2 * x)


def grain(rows, cols, seed=7):
    rng = np.random.default_rng(seed)
    total = np.zeros((rows, cols))
    for period, weight in ((3.6, 1), (1.9, .9), (1, .5)):
        lattice = rng.random((int(rows / period) + 3, int(cols / period) + 3))
        y, x = np.arange(rows) / period, np.arange(cols) / period
        i, j = y.astype(int), x.astype(int)
        v, u = smooth(y - i)[:, None], smooth(x - j)[None, :]
        total += weight * ((lattice[i][:, j] * (1 - u) + lattice[i][:, j + 1] * u) * (1 - v)
                           + (lattice[i + 1][:, j] * (1 - u) + lattice[i + 1][:, j + 1] * u) * v)
    order = total.ravel().argsort().argsort().reshape(total.shape)
    return order / (order.size - 1)


def dry_stroke(rows, cols, texture=1.35, width=.05, hardness=.65, relief=(.04, .3, .3)):
    height = np.clip(.5 + texture * (grain(rows, cols) - .5), 0, 1)
    depth = .5 - height
    pressure = np.linspace(.12, 1, cols)[None, :]
    across = np.abs((np.arange(rows) + .5) / rows * 2 - 1)[:, None]
    hard = 1 - (1 - hardness) ** 2
    exposure = np.zeros((rows, cols))
    nodes, weights = np.polynomial.legendre.leggauss(24)
    for node, weight in zip(nodes, weights):
        q = across**2 + (node**2) * (1 - across**2)
        recess = relief[0] + relief[1] * q + relief[2] * q * q
        exposure += weight / 2 * smooth((pressure / 2 - recess - (1 + recess / 4) * depth) / width)
    return 1 - np.exp(-6 * exposure * (1 - hard + hard * pressure**2))


def brush(theme):
    s = Svg(theme, 880, 606, *ALT['brush'])
    s.head(4, 14, 'Dry contact')
    for index, (title, first, second) in enumerate((('Touch', '*T* = *R* + (1 + *R*/4) *d*', '*C* = smoothstep((*p*/2 − *T*) / *W*)'),
                                                    ('Sweep', '*L* = 1 − *H* + *H* *p*²', '*E* = (1/*ℓ*) ∫ *C* *L* d*s*'),
                                                    ('Build up', '*D* += mix(min(6*E*, *B*−*D*), 6*E*, *φ*)', 'α = 1 − exp(−*D*)'))):
        x = index * 300
        s.rect(x, 32, 280, 212)
        s.label(x + 18, 176, title)
        s.math(x + 18, 202, first)
        s.math(x + 18, 226, second)

    xs = np.linspace(0, 1, 121)
    profile = .5 + .3 * np.sin(xs * 34 + .4) + .13 * np.sin(xs * 61 + 2) + .07 * np.sin(xs * 113)
    for left, low, press in ((18, 97, 12), (146, 122, 34)):
        w, base, tall = 116, 134, 46
        paper = base - tall * np.clip(profile, 0, 1)
        bowl = low - 30 * np.abs(2 * xs - 1) ** 2.4
        ground = f'M{left} {base + 14}' + ''.join(f'L{left + w * x:.1f} {y:.1f}' for x, y in zip(xs, paper)) + f'L{left + w} {base + 14}Z'
        tip = f'M{left} 50' + ''.join(f'L{left + w * x:.1f} {y:.1f}' for x, y in zip(xs, bowl)) + f'L{left + w} 50Z'
        s.defs.append(f'<clipPath id="tip{left}"><path d="{tip}"/></clipPath>')
        s.defs.append(f'<clipPath id="frame{left}"><path d="{rounded(box(left, 50, w, base - 36), 14)}"/></clipPath>')
        s.add(f'<g clip-path="url(#frame{left})">')
        s.path(ground, 'none', 'pale', 0)
        s.path(tip, 'none', 'select', 0, opacity=.7)
        s.add(f'<g clip-path="url(#tip{left})"><path d="{ground}" fill="{s.c["hot"]}"/></g>')
        s.path('M' + 'L'.join(f'{left + w * x:.1f} {y:.1f}' for x, y in zip(xs, bowl)), 'accent', width=2.5)
        s.add('</g>')
        s.arrow(f'M{left + w / 2} 58V{58 + press}', 'accent')
        s.math(left + w / 2 + 10, 70, '*p*', 15)

    y, x0, x1 = 98, 376, 504
    s.path(f'M{x0} {y}H{x1}', 'pale', width=72)
    for x, tone in ((x0, 'mid'), ((x0 + x1) / 2, 'mid'), (x1, 'ink')):
        s.add(f'<circle cx="{x}" cy="{y}" r="35" fill="none" stroke="{s.color(tone)}" stroke-width="2"/>')
    s.path(f'M{x0 + 6} {y - 12}H{x1 - 10}', 'soft', dash='1 6', end='ink')
    half = math.sqrt(35**2 - 12**2)
    s.path(f'M{440 - half:.1f} {y + 12}H{440 + half:.1f}', 'hot', width=4)
    s.rect(434, y + 6, 12, 12, 'hot', 4)
    s.math(440, y + 4, '*ℓ*', 15, 'middle')

    left, base, w, tall = 638, 136, 190, 82
    s.path(f'M{left} {base - tall}V{base}H{left + w}', 'mid')
    s.path(f'M{left} {base}' + ''.join(f'L{left + w * k / 60:.1f} {base - tall * (1 - math.exp(-4.2 * k / 60)):.1f}' for k in range(1, 61)), 'hot', width=3)
    s.math(left - 15, base - tall + 12, 'α', 15)
    s.math(left + w + 8, base + 5, '*D*', 15)

    s.rect(0, 262, 880, 62)
    s.rect(9, 271, 862, 44, 'paper', 13)
    size, levels = 2, 6
    steps = np.round(dry_stroke(17, 418) * levels).astype(int)
    for level in range(1, levels + 1):
        runs = []
        for row, line in enumerate(steps):
            edges = np.flatnonzero(np.diff(np.r_[0, line == level, 0]))
            at = 0
            for start, end in zip(edges[::2], edges[1::2]):
                runs.append(f'm{(start - at) * size} 0h{(end - start) * size}' if at else f'M{22 + start * size} {277 + row * size}h{(end - start) * size}')
                at = end
        s.add(f'<path d="{"".join(runs)}" fill="none" stroke="{s.c["graphite"]}" stroke-width="{size}" stroke-opacity="{level / levels:.2f}"/>')

    top = 374
    s.head(4, top - 16, 'Watercolor')
    s.rect(0, top, 144, 232)
    s.rect(200, top, 480, 98)
    s.rect(200, top + 134, 480, 98)
    s.rect(736, top, 144, 232)

    cx = 72
    s.rect(cx - 8, top + 16, 16, 40, 'mid', 6)
    s.rect(cx - 15, top + 44, 30, 24, 'soft', 8)
    s.path(f'M{cx - 14} {top + 66}C{cx - 20} {top + 86} {cx - 36} {top + 104} {cx - 30} {top + 132}C{cx - 25} {top + 152} {cx - 7} {top + 160} {cx} {top + 180}'
           f'C{cx + 7} {top + 160} {cx + 25} {top + 152} {cx + 30} {top + 132}C{cx + 36} {top + 104} {cx + 20} {top + 86} {cx + 14} {top + 66}Z', 'none', 'select', 0)
    for x, y, r in ((-13, 106, 4), (3, 88, 4), (12, 112, 5), (-6, 126, 5), (14, 134, 4), (-17, 134, 3), (2, 148, 4), (0, 167, 2.5)):
        s.dot(cx + x, top + y, r, 'hot')
    s.label(cx, top + 212, 'Brush', 'middle')

    cell = 25
    for row in range(3):
        for col in range(4):
            x, y = 214 + col * cell, top + 11.5 + row * cell
            s.rect(x + 1, y + 1, cell - 2, cell - 2, 'select', 7)
            dx, dy = col - 1.5, (row - 1) * 1.4
            angle = math.atan2(dx, -dy) + .35
            mx, my = x + cell / 2, y + cell / 2
            s.path(f'M{mx - 7 * math.cos(angle):.1f} {my - 7 * math.sin(angle):.1f}L{mx + 6 * math.cos(angle):.1f} {my + 6 * math.sin(angle):.1f}', 'accent', end='accent')
    s.label(336, top + 40, 'Water flow')
    s.math(336, top + 68, '∂*u*/∂*t* + *u*·∇*u* = −*g*∇*h* + *ν*∇²*u* − *u*/*τ* + *F*')

    fine, small = 6.25, grain(12, 16, 3)
    for row in range(12):
        for col in range(16):
            x, y = 214 + col * fine, top + 134 + 11.5 + row * fine
            far = math.hypot((col - 7.5) / 7.2, (row - 5.5) / 5.4) + .25 * (small[row, col] - .5)
            if far > 1:
                tone, opacity = 'pale', .5 + .5 * small[row, col]
            else:
                tone, opacity = 'hot', 1 if far > .82 else .28 + .5 * (1 - small[row, col])
            s.add(f'<rect x="{x + .5:g}" y="{y + .5:g}" width="5.25" height="5.25" rx="1.6" fill="{s.c[tone]}" fill-opacity="{opacity:.2f}"/>')
    s.label(336, top + 174, 'Paper')
    s.math(336, top + 202, "*f* ′ = *f* + Ω (*f*_{eq} − *f*)")

    s.arrow(f'M152 {top + 49}H190', 'accent')
    s.arrow(f'M152 {top + 175}H190', 'hot')
    s.arrow(f'M192 {top + 191}H154', 'hot')
    s.arrow(f'M400 {top + 126}V{top + 107}', 'accent')
    s.arrow(f'M480 {top + 106}V{top + 125}', 'accent')
    s.arrow(f'M688 {top + 183}H726', 'hot')

    s.rect(752, top + 16, 112, 168, 'paper', 13)
    ring = [2 * math.pi * k / 72 for k in range(72)]
    edge = [(808 + math.cos(a) * (36 + 3 * math.sin(3 * a + 1) + 2 * math.sin(7 * a)),
             top + 100 + math.sin(a) * (62 + 4 * math.sin(2 * a + .5) + 2.5 * math.sin(5 * a + 2) + 1.5 * math.sin(9 * a))) for a in ring]
    wash = 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in edge) + 'Z'
    s.add(f'<path d="{wash}" fill="{s.c["hot"]}" fill-opacity=".38"/><path d="{wash}" fill="none" stroke="{s.c["hot"]}" stroke-width="4.5" stroke-linejoin="round"/>')
    s.label(808, top + 212, 'Layer', 'middle')
    s.save(f'brush-{theme}.svg')


for name in THEMES:
    memory(name)
    pipeline(name)
    brush(name)
    ctk(name)

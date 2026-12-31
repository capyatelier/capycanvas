import math
from pathlib import Path

OUT = Path(__file__).parent
FONT = "'Adwaita Sans',-apple-system,BlinkMacSystemFont,'Segoe UI','Noto Sans',Helvetica,Arial,sans-serif"
PAD, CARD, FRAME, CORNER = 24, 18, 28, .2168
THEMES = {
    'light': dict(frame='#ededed', card='#fafafa', well='#dedede', ink='#2e2e32', soft='#64646b', accent='#2468bd', select='#c0d7f6',
                  hot='#ed5b00', warm='#fbd3b8', mid='#a3a3aa', pale='#d6d6d9', paper='#ffffff', graphite='#2e2e32', on='#ffffff'),
    'dark': dict(frame='#333333', card='#414141', well='#525252', ink='#fafafb', soft='#b9b9bf', accent='#3584e4', select='#40546e',
                 hot='#ed5b00', warm='#6e4a35', mid='#8c8c93', pale='#5c5c60', paper='#fafafa', graphite='#2e2e32', on='#ffffff'),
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


def paint(fill=None, stroke=None):
    named = [(kind, tone) for kind, tone in (('fill', fill), ('stroke', stroke)) if tone in THEMES['light']]
    parts = [f'{kind}="{THEMES["light"].get(tone, tone)}"' for kind, tone in (('fill', fill), ('stroke', stroke)) if tone]
    return ' '.join(parts + ([f'class="{" ".join(f"{kind[0]}-{tone}" for kind, tone in named)}"'] if named else []))


class Svg:
    def __init__(self, width, height, title, text):
        self.size, self.title, self.text_alt, self.parts, self.defs = (width, height), title, text, [], []
        for name in ('ink', 'hot', 'accent'):
            self.defs.append(f'<marker id="{name}" viewBox="0 0 10 10" refX="7.5" refY="5" markerWidth="10" markerHeight="10" '
                             f'markerUnits="userSpaceOnUse" orient="auto-start-reverse"><path d="M3.5 1L7.5 5L3.5 9" '
                             f'{paint("none", "soft" if name == "ink" else name)} stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></marker>')

    def add(self, part):
        self.parts.append(part)

    def shape(self, points, fill, radius=CARD, stroke='none', width=1.5, opacity=1):
        extra = f' stroke-width="{width}"' if stroke != 'none' else ''
        extra += f' fill-opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<path d="{rounded(points, radius)}" {paint(fill, stroke)}{extra}/>')

    def rect(self, x, y, w, h, fill='card', r=CARD, stroke='none', width=1.5):
        self.shape(box(x, y, w, h), fill, min(r, w / 2, h / 2), stroke, width)

    def path(self, d, stroke='soft', fill='none', width=2, dash=None, end=None, opacity=1):
        extra = f' stroke-dasharray="{dash}"' if dash else ''
        extra += f' marker-end="url(#{end})"' if end else ''
        extra += f' opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<path d="{d}" {paint(fill, stroke)} stroke-width="{width}" '
                 f'stroke-linecap="round" stroke-linejoin="round"{extra}/>')

    def dot(self, x, y, r, fill, opacity=1):
        extra = f' fill-opacity="{opacity}"' if opacity != 1 else ''
        self.add(f'<circle cx="{x:.1f}" cy="{y:.1f}" r="{r:.1f}" {paint(fill)}{extra}/>')

    def arrow(self, d, tone='ink'):
        self.path(d, {'ink': 'soft'}.get(tone, tone), end=tone)

    def text(self, x, y, value, size=14, fill='soft', weight=400, anchor='start', gap=5):
        for index, line in enumerate(value.split('\n')):
            self.add(f'<text x="{x:g}" y="{y + index * (size + gap):g}" font-size="{size}" font-weight="{weight}" '
                     f'{paint(fill)} text-anchor="{anchor}">{line}</text>')

    def head(self, x, y, value, more=None):
        extra = f'<tspan dx="10" font-size="14" font-weight="400" {paint("soft")}>{more}</tspan>' if more else ''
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
        parts = ''.join(self.defs + self.parts)
        dark = ''.join(f'.{kind[0]}-{tone}{{{kind}:{value}}}' for kind in ('fill', 'stroke') for tone, value in THEMES['dark'].items()
                       if value != THEMES['light'][tone] and (tone == 'frame' or f'{kind[0]}-{tone}' in parts))
        body = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{-PAD} {-PAD} {w + 2 * PAD} {h + 2 * PAD}" width="{w + 2 * PAD}" height="{h + 2 * PAD}" '
                f'role="img" aria-labelledby="t d" font-family="{FONT}"><title id="t">{self.title}</title><desc id="d">{self.text_alt}</desc>'
                f'<style>@media (prefers-color-scheme:dark){{{dark}}}</style><defs>{"".join(self.defs)}</defs>'
                f'<path d="{rounded(box(-PAD, -PAD, w + 2 * PAD, h + 2 * PAD), FRAME)}" {paint("frame")}/>'
                f'{"".join(self.parts)}</svg>\n')
        (OUT / name).write_text(body)

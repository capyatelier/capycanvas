import argparse
import csv
import hashlib
import io
import json
import math
import re
import struct
import unicodedata
import urllib.request
import zipfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import brotli
import fontTools
from fontTools import subset
from fontTools.misc.transform import Transform
from fontTools.ttLib import TTFont, woff2

from font_forms import (Punctuation, SpareGlyphs, add_glyph, add_square_cells, bounds, cell_top, keep_languages, middle, rename,
                        separate_lookalikes, substitutions, turned_colon)
from ui_fonts import double_byte

ROOT = Path(__file__).resolve().parents[2]
TABLES = Path(__file__).resolve().parent / 'font-library'
LIBRARY = ROOT / 'assets/fonts/library'
LIST = ROOT / 'crates/font-library/data/library.json'
CONTENTS = ROOT / 'crates/font-library/tests/contents.tsv'
TOOLS = {'fonttools': (fontTools.version, '4.69.1'), 'brotli': (brotli.__version__, '1.2.1')}
CHARACTER_SETS = {
    'euc_jp': (range(0xB0, 0xF5), range(0xA1, 0xFF)),
    'gb2312': (range(0xB0, 0xF8), range(0xA1, 0xFF)),
    'big5': (range(0xA4, 0xC7), [*range(0x40, 0x7F), *range(0xA1, 0xFF)]),
}
SERIF_FEATURES = ['ccmp', 'locl', 'calt', 'liga', 'kern', 'vert', 'vrt2', 'vkrn', 'palt', 'vpal', 'halt', 'vhal', 'mark', 'mkmk', 'ruby']
SELECTORS = {0xFE00, 0xFE01}
LEFT_OUT = {'bakudai': '撚'}
DELA_MARKS = '—…※、。〈〉《》「」『』【】〔〕＃＊，．／＼｛｝～'
PUBLIC_ICONS = {*range(0x23FB, 0x23FF), 0x2630, 0x2665, 0x26A1, *range(0x276C, 0x2772), 0x2B58}
APPLE_ICONS = {
    0xE635, 0xE699, 0xE711, 0xE748, 0xE755, 0xE8E8, 0xED41, 0xED42, 0xEFBE, 0xF0BD, 0xF0BE, 0xF179, 0xF267, 0xF2E9, 0xF2EB, 0xF302,
    0xF0035, 0xF0036, 0xF0037, 0xF0038, 0xF0039, 0xF06E5, 0xF0C91,
}
BROKEN_ICONS = {0xEC03}
ICONS = 'symbols-nerd-font'
ICON_FILES = {'symbols-nerd-font-ofl': ('pom', 'weather'), 'symbols-nerd-font-cc-by': ('fa', 'cod'), 'symbols-nerd-font-apache': ('md',)}
MEANT_EMPTY = {0x115F, 0x1160, 0x2800, 0x3164, 0xFFA0}
BLANK_DIGITS = {'dseg7-classic': {ord('!')}, 'dseg14-classic': {ord('!')}}
STYLES = {'copperplate-cc-heavy': ('Regular', 400)}
WIDTHS = {1: 50, 2: 62.5, 3: 75, 4: 87.5, 5: 100, 6: 112.5, 7: 125, 8: 150, 9: 200}
COMPONENT_FLAGS = 0x1E04
LOCALES = {0x411: 'ja', 0x412: 'ko', 0x804: 'zh-Hans', 0x404: 'zh-Hant'}


def table(name):
    with open(TABLES / name, encoding='utf-8', newline='') as rows:
        return list(csv.DictReader(rows, delimiter='\t', quoting=csv.QUOTE_NONE))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def ranges(text):
    return {code for part in text.split() for low, _, high in [part.partition('-')] for code in range(int(low, 16), int(high or low, 16) + 1)}


def original(row, folder):
    kept = folder / (row['archive sha256'] or row['sha256'])
    if not kept.exists():
        if row['address'].endswith('/troubleside-font-f58132'):
            raise SystemExit(f"Download {row['file']} by hand from {row['address']} and save the font as {kept}")
        with urllib.request.urlopen(row['address']) as answer:
            kept.write_bytes(answer.read())
    data = kept.read_bytes()
    if row['archive sha256']:
        if digest(data) != row['archive sha256']:
            raise SystemExit(f"{row['address']} changed: {digest(data)}")
        data = zipfile.ZipFile(io.BytesIO(data)).read(row['member'])
    if digest(data) != row['sha256']:
        raise SystemExit(f"{row['file']} is not the file in sources.tsv: {digest(data)}")
    return data


def opened(data, face=-1):
    return TTFont(io.BytesIO(data), fontNumber=face, recalcTimestamp=False)


def saved(font):
    out = io.BytesIO()
    font.save(out)
    return out.getvalue()


def cut(font, codes, features=('*',), hinting=False, glyphs=()):
    options = subset.Options()
    options.layout_features = list(features)
    options.name_IDs = options.name_languages = ['*']
    options.notdef_outline = True
    options.hinting = hinting
    options.drop_tables += ['kern', 'VDMX', 'hdmx', 'LTSH', 'PCLT']
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=sorted(codes), glyphs=glyphs)
    subsetter.subset(font)


def characters(family):
    row = next(row for row in table('characters.tsv') if row['family'] == family)
    codes = ranges(row['more']) | {ord(char) for name in row['sets'].split() for char in double_byte(name, *CHARACTER_SETS[name])}
    return codes - {ord(char) for char in LEFT_OUT.get(family, '')}


def separate_marks(font, grid=1):
    separate_lookalikes(font)
    Punctuation(font, grid=grid).apply()


def capy_antique(font, _):
    cut(font, characters('shippori-antique'))
    rename(font, 'Capy Antique', 'fewer characters.')


def capy_gungsuh(font, _):
    cut(font, characters('gungsuh'))
    rename(font, 'Capy Gungsuh', 'fewer characters.')


def capy_brush(font, _):
    cut(font, characters('bakudai'))
    separate_marks(font)
    rename(font, 'Capy Brush', 'fewer characters, punctuation by language.')


def capy_wenkai(font, _):
    cut(font, characters('lxgw-wenkai-gb-lite') | SELECTORS)
    separate_marks(font)
    rename(font, 'Capy WenKai', 'fewer characters, punctuation by language.')


def capy_marker_gothic(font, _):
    separate_marks(font)
    rename(font, 'Capy Marker Gothic', 'punctuation by language.')


def capy_lubrifont(font, _):
    separate_marks(font)
    rename(font, 'Capy Lubrifont', 'punctuation by language, similar characters kept apart.')


def capy_pixel(font, _):
    separate_marks(font, grid=font['head'].unitsPerEm // 12)
    rename(font, 'Capy Pixel', 'punctuation by language.')


def capy_round_gothic(font, _):
    separate_marks(font)
    rename(font, 'Capy Round Gothic', 'punctuation by language.')


def turned(font, glyph):
    middle_x, middle_y = font['hmtx'][glyph][0] / 2, cell_top(font) - font['head'].unitsPerEm / 2
    return Transform().translate(middle_x, middle_y).rotate(-1.5707963267948966).translate(-middle_x, -middle_y)


def capy_poster_gothic(font, sources):
    dela, cmap = opened(sources['dela-gothic-one']), font.getBestCmap()
    add_square_cells(font, 880)
    gsub = font['GSUB'].table
    down = substitutions(gsub, range(len(gsub.FeatureList.FeatureRecord)), ('vert',))
    for char in '「」ー':
        plain = cmap[ord(char)]
        x, y = middle(bounds(font, plain))
        to_x, to_y = turned(font, plain).transformPoint((x, y))
        x, y = middle(bounds(font, down[plain]))
        glyph = font['glyf'][down[plain]]
        glyph.coordinates.translate((round(to_x - x), round(to_y - y)))
        glyph.recalcBounds(font['glyf'])
        font['hmtx'][down[plain]] = (font['hmtx'][plain][0], glyph.xMin)
        font['vmtx'][down[plain]] = (font['head'].unitsPerEm, cell_top(font) - glyph.yMax)
    marks = Punctuation(font)
    for char in '『』':
        plain = cmap[ord(char)]
        marks.vertical[plain] = add_glyph(font, f'mark{ord(char):04X}.down', plain, turned(font, plain))
    marks.apply(japanese={cmap[ord(char)]: add_glyph(font, f'mark{ord(char):04X}.japanese', dela.getBestCmap()[ord(char)], origin=dela) for char in DELA_MARKS})
    rename(font, 'Capy Poster Gothic', 'punctuation by language, the Japanese marks from Dela Gothic One, cells for vertical text.')


def capy_serif_cjk(font, _):
    codes, colon = characters('noto-serif-cjk'), turned_colon(font)
    keep_languages(font, {'ZHS ', 'ZHT '})
    cut(font, codes | SELECTORS | SpareGlyphs.codes(font, codes), SERIF_FEATURES, hinting=True, glyphs=[colon])
    separate_lookalikes(font)
    Punctuation(font, spare=SpareGlyphs(font, codes)).apply(turned=colon)
    rename(font, 'Capy Serif CJK', 'Chinese only, fewer characters, punctuation by language, similar characters kept apart.')


def capy_troubleside(font, _):
    for char in (0x300, 0x301):
        glyph = font.getBestCmap()[char]
        font['hmtx'][glyph] = (0, font['hmtx'][glyph][1])
    rename(font, 'Capy TroubleSide', 'the two combining accents have no width.')


def icon_file(file):
    def change(font, _):
        prefix = {code: name.split('-')[0] for code, name in font.getBestCmap().items() if code > 0x20}
        named = {name for names in ICON_FILES.values() for name in names}
        wanted = set(ICON_FILES.get(file, set(prefix.values()) - named))
        cut(font, {code for code, name in prefix.items() if name in wanted} - PUBLIC_ICONS - APPLE_ICONS - BROKEN_ICONS)
        rename(font, ICON_NAMES[file], 'one file per licence, without Apple logos.')
    return change


ICON_NAMES = {ICONS: 'Capy Icons', 'symbols-nerd-font-ofl': 'Capy Icons Weather', 'symbols-nerd-font-cc-by': 'Capy Icons Web',
              'symbols-nerd-font-apache': 'Capy Icons Material'}
CHANGES = {
    'bakudai': capy_brush,
    'chillroundf': capy_round_gothic,
    'fusion-pixel-12px-mono-sc': capy_pixel,
    'gungsuh': capy_gungsuh,
    'lxgw-marker-gothic': capy_marker_gothic,
    'lxgw-wenkai-gb-lite': capy_wenkai,
    'mantou-sans': capy_poster_gothic,
    'noto-serif-cjk': capy_serif_cjk,
    'shippori-antique': capy_antique,
    'troubleside': capy_troubleside,
    'wdxl-lubrifont-sc': capy_lubrifont,
    **{file: icon_file(file) for file in ICON_NAMES},
}
CHINESE_FACE = {'noto-serif-cjk': 2}


def finished(file, sources):
    data = sources[file]
    if file not in CHANGES:
        return data
    font = opened(data, CHINESE_FACE.get(file, -1))
    CHANGES[file](font, sources)
    return saved(font)


def packed(data):
    font = opened(data)
    font.flavor = 'woff2'
    font.flavorData = woff2.WOFF2FlavorData(transformedTables=('glyf', 'loca', 'hmtx') if 'glyf' in font else ())
    compress = brotli.compress
    woff2.brotli.compress = lambda content, mode: compress(content, mode=mode, quality=11, lgwin=24)
    try:
        return saved(font)
    finally:
        woff2.brotli.compress = compress


def empty_glyphs(font):
    if 'glyf' in font:
        painted = {record.BaseGlyph for record in font['COLR'].table.BaseGlyphList.BaseGlyphPaintRecord} if 'COLR' in font else set()
        return {name for name in font.getGlyphOrder() if font['glyf'][name].numberOfContours == 0} - painted
    return {name for name in set(font.getBestCmap().values()) if bounds(font, name) is None}


def built_from_parts(font):
    lookups = font['GSUB'].table.LookupList if 'GSUB' in font else None
    tables = [getattr(table, 'ExtSubTable', table) for lookup in (lookups.Lookup if lookups else ()) for table in lookup.SubTable]
    replaced = {name for table in tables if table.LookupType in (1, 2) for name in table.mapping}
    return {name for code, name in font.getBestCmap().items() if name in replaced and unicodedata.category(chr(code)).startswith('L')}


def letters(font, family):
    empty = empty_glyphs(font) - built_from_parts(font)
    blank = MEANT_EMPTY | BLANK_DIGITS.get(family, set())
    return sorted(code for code, name in font.getBestCmap().items() if unicodedata.category(chr(code)) != 'Cc'
                  and (name not in empty or code in blank or unicodedata.category(chr(code)) in ('Zs', 'Zl', 'Zp', 'Cf', 'Mn')))


def runs(codes):
    joined = []
    for code in codes:
        if joined and joined[-1][1] == code - 1:
            joined[-1][1] = code
        else:
            joined.append([code, code])
    return joined


def letter_text(codes):
    parts, end = [], -1
    for low, high in runs(codes):
        parts.append(f'{low - end - 1:x}' + (f'-{high - low:x}' if high > low else ''))
        end = high
    return ' '.join(parts)


def number(value):
    return int(value) if value == int(value) else value


def slant(font):
    caret = font['hhea']
    return round(abs(font['post'].italicAngle) or abs(math.degrees(math.atan2(caret.caretSlopeRun, caret.caretSlopeRise))), 2)


def instances(font, name, compact):
    found = []
    for instance in font['fvar'].instances if 'fvar' in font else ():
        style = name.getDebugName(instance.subfamilyNameID)
        postscript = name.getDebugName(instance.postscriptNameID) if instance.postscriptNameID not in (0, 0xFFFF) else None
        found.append({'style': style, 'postscript': postscript or f"{compact}-{re.sub('[^A-Za-z0-9]', '', style)}",
                      'axes': {tag: number(value) for tag, value in instance.coordinates.items()}})
    return found


def described(file, family, data, pack):
    font = opened(data)
    name, system = font['name'], font['OS/2']
    style, weight = STYLES.get(file, (name.getDebugName(17) or name.getDebugName(2), system.usWeightClass))
    features = font['GSUB'].table.FeatureList if 'GSUB' in font else None
    return {
        'family': name.getDebugName(16) or name.getDebugName(1), 'style': style,
        'full': name.getDebugName(4), 'postscript': name.getDebugName(6), 'version': name.getDebugName(5),
        'weight': weight, 'width': WIDTHS[system.usWidthClass], 'slant': number(slant(font)),
        'italic': bool(system.fsSelection & 0x201 or font['head'].macStyle & 2),
        'vertical': 'vmtx' in font and any(record.FeatureTag in ('vert', 'vrt2') for record in (features.FeatureRecord if features else ())),
        'axes': {axis.axisTag: [number(axis.minValue), number(axis.defaultValue), number(axis.maxValue)] for axis in font['fvar'].axes} if 'fvar' in font else {},
        'instances': instances(font, name, name.getDebugName(25) or (name.getDebugName(16) or name.getDebugName(1)).replace(' ', '')),
        'letters': letter_text(letters(font, family)),
        'bytes': len(data), 'sha256': digest(data),
        'packed': {'file': f'{file}.woff2', 'bytes': len(pack), 'sha256': digest(pack)} if pack else None,
    }


def local_names(font):
    return {LOCALES[record.langID]: record.toUnicode() for record in font['name'].names
            if record.nameID in (1, 16) and record.platformID == 3 and record.langID in LOCALES and any(ord(char) > 0x7F for char in record.toUnicode())}


def former_names(font):
    names = {record.toUnicode().removesuffix('-Regular') if record.nameID in (1, 16) else record.toUnicode()
             for record in font['name'].names if record.nameID in (1, 4, 6, 16)}
    return sorted(name for name in names if any(map(str.isalnum, name)))


def outline(glyph, order):
    if glyph.numberOfContours == 0:
        return b'\0'
    box = struct.pack('>4h', glyph.xMin, glyph.yMin, glyph.xMax, glyph.yMax)
    hints = getattr(glyph, 'program', None)
    hints = hints.getBytecode() if hints else b''
    if glyph.isComposite():
        parts = []
        for part in glyph.components:
            anchor = (part.firstPt, part.secondPt) if hasattr(part, 'firstPt') else (part.x, part.y)
            matrix = getattr(part, 'transform', ((1, 0), (0, 1)))
            parts.append(struct.pack('>HH2i4h', part.flags & COMPONENT_FLAGS, order[part.glyphName], *anchor, *(round(value * 16384) for row in matrix for value in row)))
        return b'\2' + box + b''.join(parts) + hints
    points = b''.join(struct.pack('>2hB', x, y, on & 1) for (x, y), on in zip(glyph.coordinates, glyph.flags))
    return b'\1' + box + struct.pack(f'>H{glyph.numberOfContours}H', glyph.numberOfContours, *glyph.endPtsOfContours) + points + hints


def contents(data):
    font, whole = opened(data), hashlib.sha256()
    for tag in sorted(set(font.reader.keys()) - {'DSIG', 'glyf', 'loca'}):
        raw = bytearray(font.reader[tag])
        if tag == 'head':
            raw[8:12], raw[50:52] = bytes(4), bytes(2)
            raw[16] &= ~0x08
        if tag == 'hmtx':
            raw = b''.join(struct.pack('>Hh', *font['hmtx'][name]) for name in font.getGlyphOrder())
        whole.update(tag.encode() + struct.pack('>I', len(raw)) + raw)
    if 'glyf' in font:
        for name in font.getGlyphOrder():
            whole.update(outline(font['glyf'][name], font.getReverseGlyphMap()))
    return whole.hexdigest()


class Originals(dict):
    def __init__(self, folder):
        super().__init__()
        self.folder, self.rows = folder, {row['file']: row for row in table('sources.tsv')}

    def __missing__(self, file):
        self[file] = original(self.rows[ICONS if file in ICON_FILES else file], self.folder)
        return self[file]


def made(file, family, folder):
    originals = Originals(folder)
    data = finished(file, originals)
    pack = packed(data)
    (LIBRARY / f'{file}.woff2').write_bytes(pack)
    font = opened(originals[file], CHINESE_FACE.get(file, -1))
    former = former_names(font) if file in CHANGES and file not in ICON_FILES else []
    return family, described(file, family, data, pack), contents(data), {} if file in CHANGES else local_names(font), former


def built_in(row):
    data = (ROOT / 'crates/layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf').read_bytes()
    return row['family'], described(None, row['family'], data, None), contents(data), {}, []


def check_kept(fonts):
    before = {face['postscript']: face['sha256'] for font in json.loads(LIST.read_text(encoding='utf-8'))['fonts'] for face in font['faces']} if LIST.exists() else {}
    after = {face['postscript']: face['sha256'] for font in fonts for face in font['faces']}
    changed = [name for name, sha in before.items() if after.get(name) != sha]
    if changed:
        raise SystemExit(f"Drawings keep the hash of a font forever. These came out different: {', '.join(changed)}")


def written(fonts, groups, kinds):
    def line(value):
        return json.dumps(value, ensure_ascii=False, separators=(',', ':'))
    rows = []
    for font in fonts:
        head = line({key: value for key, value in font.items() if key != 'faces'})[:-1]
        rows.append(head + ',"faces":[\n' + ',\n'.join(line(face) for face in font['faces']) + ']}')
    return ('{"groups":[\n' + ',\n'.join(map(line, groups)) + '],\n"letters":[\n' + ',\n'.join(map(line, kinds)) + '],\n"fonts":[\n' + ',\n'.join(rows) + ']}\n')


def main():
    parser = argparse.ArgumentParser(description='Make the bundled fonts and their list from the original downloads.')
    parser.add_argument('originals', type=Path, help='a folder for the downloads, reused when it already has them')
    parser.add_argument('--workers', type=int, default=2)
    parser.add_argument('--unreleased', action='store_true', help='let fonts in the list change; only before a release has them')
    args = parser.parse_args()
    for tool, (found, wanted) in TOOLS.items():
        if found != wanted:
            raise SystemExit(f'{tool} is {found}, but the files need {wanted}')
    args.originals.mkdir(parents=True, exist_ok=True)
    LIBRARY.mkdir(parents=True, exist_ok=True)
    files = {row['file']: row['family'] for row in table('sources.tsv') if row['family']} | {file: file for file in ICON_FILES}
    for file in Originals(args.originals).rows:
        Originals(args.originals)[file]
    with ProcessPoolExecutor(args.workers) as pool:
        results = list(pool.map(made, files, files.values(), [args.originals] * len(files)))
    results += [built_in(row) for row in table('families.tsv') if row['family'] == 'noto-sans-cjk']
    kinds, fonts = {}, []
    for row in table('families.tsv'):
        mine = [result for result in results if result[0] == row['family']]
        faces = [face for _, face, _, _, _ in mine]
        for face in faces:
            face['letters'] = kinds.setdefault(face['letters'], len(kinds))
        faces.sort(key=lambda face: (face['width'] != 100, face['italic'], face['weight']))
        local = {language: name for _, _, _, names, _ in mine for language, name in sorted(names.items())}
        former = sorted({name for *_, names in mine for name in names})
        fonts.append({'id': row['family'], 'name': row['name'], 'local': local, 'also': former, 'faces': faces})
    if not args.unreleased:
        check_kept(fonts)
    groups = [[row['group'], row['families'].split()] for row in table('groups.tsv')]
    for path in (LIST, CONTENTS):
        path.parent.mkdir(parents=True, exist_ok=True)
    LIST.write_text(written(fonts, groups, kinds), encoding='utf-8')
    CONTENTS.write_text(''.join(f"{face['packed']['file']}\t{inside}\n" for _, face, inside, _, _ in results if face['packed']), encoding='utf-8')
    print(f"{len(fonts)} fonts, {len(files)} files, {sum(path.stat().st_size for path in LIBRARY.glob('*.woff2'))} bytes, list {LIST.stat().st_size} bytes")


if __name__ == '__main__':
    main()

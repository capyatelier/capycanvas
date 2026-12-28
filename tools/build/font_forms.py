from copy import copy, deepcopy
from unicodedata import normalize

from fontTools.misc.transform import Transform
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables import otTables

STOPS = '、。，．'
SHOUTS = '！？'
COLONS = '：；'
MARKS = STOPS + SHOUTS + COLONS
CORNER, CENTRE = 0xFE00, 0xFE01
SCRIPTS = ('bopo', 'cyrl', 'grek', 'hang', 'hani', 'kana', 'latn')
JAPANESE, MAINLAND = 'JAN ', 'ZHS '
TRADITIONAL = ('ZHT ', 'ZHH ', 'ZHTM')
LANGUAGES = (JAPANESE, MAINLAND, *TRADITIONAL)
FORM_FEATURES = ('locl', 'vert', 'vrt2')
FAMILY_NAMES = {1, 2, 3, 4, 6, 16, 17, 18, 20, 21, 22, 25}


def bounds(font, glyph):
    glyphs = font.getGlyphSet()
    pen = BoundsPen(glyphs)
    glyphs[glyph].draw(pen)
    return pen.bounds


def middle(box):
    return (box[0] + box[2]) / 2, (box[1] + box[3]) / 2


def cell_top(font):
    box = bounds(font, font.getBestCmap()[ord('一')])
    if 'VORG' in font:
        return font['VORG'].defaultVertOriginY
    return box[3] + font['vmtx'][font.getBestCmap()[ord('一')]][1]


def add_square_cells(font, top):
    em = font['head'].unitsPerEm
    vhea = font['vhea'] = newTable('vhea')
    vhea.tableVersion = 0x00011000
    vhea.ascent, vhea.descent, vhea.lineGap = em // 2, -em // 2, 0
    vhea.advanceHeightMax = em
    vhea.minTopSideBearing = vhea.minBottomSideBearing = vhea.yMaxExtent = 0
    vhea.caretSlopeRise, vhea.caretSlopeRun, vhea.caretOffset = 0, 1, 0
    vhea.reserved1 = vhea.reserved2 = vhea.reserved3 = vhea.reserved4 = vhea.metricDataFormat = 0
    vhea.numberOfVMetrics = 0
    vmtx = font['vmtx'] = newTable('vmtx')
    vmtx.metrics = {name: (em, top - getattr(font['glyf'][name], 'yMax', 0)) for name in font.getGlyphOrder()}


def add_glyph(font, name, source, move=Transform(), origin=None):
    origin = origin or font
    pen = TTGlyphPen(None)
    recording = DecomposingRecordingPen(origin.getGlyphSet())
    origin.getGlyphSet()[source].draw(recording)
    recording.replay(TransformPen(pen, move))
    font.setGlyphOrder([*font.getGlyphOrder(), name])
    glyph = font['glyf'][name] = pen.glyph()
    glyph.recalcBounds(font['glyf'])
    font['hmtx'][name] = (origin['hmtx'][source][0], glyph.xMin)
    font['vmtx'][name] = (font['head'].unitsPerEm, cell_top(font) - glyph.yMax)
    return name


def turned_colon(font):
    gsub, colon = font['GSUB'].table, font.getBestCmap()[ord('：')]
    japanese = next(system for script, language, system in language_systems(gsub) if script == 'hani' and language == JAPANESE)
    return substitutions(gsub, japanese.FeatureIndex, ('vert',))[substitutions(gsub, japanese.FeatureIndex, ('locl',)).get(colon, colon)]


class SpareGlyphs:
    COUNT = 33

    @classmethod
    def codes(cls, font, wanted):
        gsub, cmap = font['GSUB'].table, font.getBestCmap()
        used = {glyph for index in range(len(gsub.LookupList.Lookup)) for mapping in single_substitutions(gsub, index) for pair in mapping.items() for glyph in pair}
        return set(sorted(code for code, name in cmap.items() if code >= 0x20000 and code not in wanted and name not in used)[:cls.COUNT])

    def __init__(self, font, keep):
        self.font = font
        cmap = font.getBestCmap()
        self.names = [cmap[code] for code in sorted(cmap, reverse=True) if code >= 0x20000 and code not in keep]
        spare = set(self.names)
        for table in font['cmap'].tables:
            if table.format != 14:
                table.cmap = {code: name for code, name in table.cmap.items() if name not in spare}

    def copy_of(self, source):
        font, name = self.font, self.names.pop()
        top = font['CFF2'].cff.topDictIndex[0]
        strings, order = top.CharStrings, font.getReverseGlyphMap()
        strings.charStringsIndex.items[strings.charStrings[name]] = copy(strings[source])
        top.FDSelect.gidArray[order[name]] = top.FDSelect[order[source]]
        for tag in ('hmtx', 'vmtx'):
            font[tag][name] = font[tag][source]
        for tag, attributes in (('HVAR', ('AdvWidthMap', 'LsbMap', 'RsbMap')), ('VVAR', ('AdvHeightMap', 'TsbMap', 'BsbMap', 'VOrgMap'))):
            for attribute in attributes:
                variation = getattr(font[tag].table, attribute, None) if tag in font else None
                if variation is not None and source in variation.mapping:
                    variation.mapping[name] = variation.mapping[source]
        origins = font['VORG'].VOriginRecords
        origins.pop(name, None)
        if source in origins:
            origins[name] = origins[source]
        for index in range(len(font['GPOS'].table.LookupList.Lookup)):
            for subtable in single_subtables(font['GPOS'].table, index):
                glyphs = subtable.Coverage.glyphs
                places = dict(zip(glyphs, subtable.Value if subtable.Format == 2 else [subtable.Value] * len(glyphs)))
                places.pop(name, None)
                if source in places:
                    places[name] = places[source]
                subtable.Coverage.glyphs = sorted(places, key=order.get)
                if subtable.Format == 2:
                    subtable.Value = [places[glyph] for glyph in subtable.Coverage.glyphs]
                    subtable.ValueCount = len(places)
        return name


def single_subtables(table, lookup_index):
    for subtable in table.LookupList.Lookup[lookup_index].SubTable:
        subtable = getattr(subtable, 'ExtSubTable', subtable)
        if subtable.LookupType == 1:
            yield subtable


def single_substitutions(gsub, lookup_index):
    for subtable in single_subtables(gsub, lookup_index):
        yield subtable.mapping


def substitutions(gsub, feature_indexes, tags):
    lookups = {lookup for index in feature_indexes for record in [gsub.FeatureList.FeatureRecord[index]]
               if record.FeatureTag in tags for lookup in record.Feature.LookupListIndex}
    merged = {}
    for lookup in sorted(lookups):
        for mapping in single_substitutions(gsub, lookup):
            for old, new in mapping.items():
                merged.setdefault(old, new)
    return merged


def language_systems(gsub):
    for record in gsub.ScriptList.ScriptRecord:
        for system in record.Script.LangSysRecord:
            yield record.ScriptTag, system.LangSysTag, system.LangSys


def keep_languages(font, languages):
    for tag in ('GSUB', 'GPOS'):
        for record in font[tag].table.ScriptList.ScriptRecord:
            record.Script.LangSysRecord = [system for system in record.Script.LangSysRecord if system.LangSysTag in languages]
            record.Script.LangSysCount = len(record.Script.LangSysRecord)


def add_language_systems(gsub):
    scripts = {record.ScriptTag: record for record in gsub.ScriptList.ScriptRecord}
    fallback = next(scripts[tag] for tag in ('DFLT', 'kana', 'latn') if tag in scripts)
    for tag in SCRIPTS:
        if tag not in scripts:
            record = scripts[tag] = otTables.ScriptRecord()
            record.ScriptTag = tag
            record.Script = otTables.Script()
            record.Script.DefaultLangSys = deepcopy(fallback.Script.DefaultLangSys)
            record.Script.LangSysRecord = []
        script = scripts[tag].Script
        systems = {system.LangSysTag: system.LangSys for system in script.LangSysRecord}
        for language in LANGUAGES:
            if language not in systems:
                system = otTables.LangSysRecord()
                system.LangSysTag = language
                system.LangSys = deepcopy(systems.get('ZHT ', script.DefaultLangSys) if language in TRADITIONAL else script.DefaultLangSys)
                systems[language] = system.LangSys
                script.LangSysRecord.append(system)
        script.LangSysRecord.sort(key=lambda system: system.LangSysTag)
        script.LangSysCount = len(script.LangSysRecord)
    gsub.ScriptList.ScriptRecord = [scripts[tag] for tag in sorted(scripts)]
    gsub.ScriptList.ScriptCount = len(scripts)


def add_lookup(gsub, mapping):
    subtable = otTables.SingleSubst()
    subtable.mapping = dict(mapping)
    lookup = otTables.Lookup()
    lookup.LookupType, lookup.LookupFlag = 1, 0
    lookup.SubTable, lookup.SubTableCount = [subtable], 1
    gsub.LookupList.Lookup.append(lookup)
    gsub.LookupList.LookupCount = len(gsub.LookupList.Lookup)
    return gsub.LookupList.LookupCount - 1


def add_feature(gsub, system, tag, lookup):
    records = gsub.FeatureList.FeatureRecord
    current = next((index for index in system.FeatureIndex if records[index].FeatureTag == tag), None)
    record = otTables.FeatureRecord()
    record.FeatureTag = tag
    record.Feature = otTables.Feature()
    record.Feature.FeatureParams = None
    record.Feature.LookupListIndex = [*(records[current].Feature.LookupListIndex if current is not None else []), lookup]
    record.Feature.LookupCount = len(record.Feature.LookupListIndex)
    same = next((index for index, other in enumerate(records) if other.FeatureTag == tag and other.Feature.LookupListIndex == record.Feature.LookupListIndex), None)
    if same is None:
        records.append(record)
        same = len(records) - 1
    system.FeatureIndex = [index for index in system.FeatureIndex if index != current] + [same]
    system.FeatureCount = len(system.FeatureIndex)


def sort_features(gsub):
    records = gsub.FeatureList.FeatureRecord
    order = sorted(range(len(records)), key=lambda index: (records[index].FeatureTag, index))
    place = {old: new for new, old in enumerate(order)}
    gsub.FeatureList.FeatureRecord = [records[index] for index in order]
    gsub.FeatureList.FeatureCount = len(records)
    for record in gsub.ScriptList.ScriptRecord:
        for system in [record.Script.DefaultLangSys, *(other.LangSys for other in record.Script.LangSysRecord)]:
            if system:
                system.FeatureIndex = sorted(place[index] for index in system.FeatureIndex)


class Punctuation:
    def __init__(self, font, grid=1, spare=None):
        self.font, self.grid, self.spare = font, grid, spare
        self.em = font['head'].unitsPerEm
        self.top = cell_top(font)
        self.across, self.down = {}, {}
        gsub = font['GSUB'].table
        cmap = font.getBestCmap()
        self.plain = {mark: cmap[ord(mark)] for mark in MARKS}
        everywhere = range(len(gsub.FeatureList.FeatureRecord))
        self.vertical = substitutions(gsub, everywhere, ('vert', 'vrt2'))
        self.candidates = {mark: [plain] for mark, plain in self.plain.items()}
        for table in font['cmap'].tables:
            if table.format == 14:
                for pairs in table.uvsDict.values():
                    for code, name in pairs:
                        if chr(code) in self.candidates and name:
                            self.candidates[chr(code)].append(name)
        for _, _, system in language_systems(gsub):
            local = substitutions(gsub, system.FeatureIndex, ('locl',))
            for mark, plain in self.plain.items():
                self.candidates[mark].append(local.get(plain, plain))

    def ink(self, glyph, down=False):
        x, y = middle(bounds(self.font, glyph))
        width = self.font['hmtx'][glyph][0]
        if down:
            return (x - width / 2) / self.em, (y - self.top) / self.em
        return (x - (width / 2)) / self.em, (y - self.top) / self.em + 0.5

    def fits(self, mark, place, glyph, down):
        x, y = self.ink(glyph, down)
        half = self.font['hmtx'][glyph][0] / self.em / 2
        if place == CENTRE:
            return abs(x) <= 0.06 and abs(y + (0.5 if down else 0)) <= (0.13 if mark in '！？；' else 0.06)
        if down:
            return 0.15 <= x <= 0.45 and (-0.33 <= y <= -0.05 if mark in STOPS else abs(y + 0.5) <= 0.2)
        return x + half <= 0.33 and (mark not in STOPS or y <= -0.2)

    def shift(self, mark, place, glyph, down):
        x0, y0, x1, y1 = bounds(self.font, glyph)
        x, y = middle((x0, y0, x1, y1))
        width = self.font['hmtx'][glyph][0]
        if place == CENTRE:
            level = {'！': y, '？': y}.get(mark, middle(bounds(self.font, self.plain['：']))[1] if mark in COLONS else y)
            return width / 2 - x, 0 if mark in SHOUTS else self.top - self.em / 2 - level
        if mark in STOPS:
            if down:
                return width / 2 + 0.28 * self.em - x, self.top - 0.2 * self.em - y
            return 0.08 * self.em - x0, (0 if mark == '．' else -0.08 * self.em) - y0
        return (width / 2 if down else 0) + 0.25 * self.em - x, 0

    def snapped(self, distance):
        return round(distance / self.grid) * self.grid

    def draw(self, name, source, move=Transform()):
        if self.spare:
            return self.spare.copy_of(source)
        return add_glyph(self.font, name, source, move)

    def form(self, mark, place, down=False, centred=None):
        candidates = self.candidates[mark]
        if down:
            candidates = [self.vertical[glyph] for glyph in candidates if glyph in self.vertical] + candidates
        name = f"mark{ord(mark):04X}.{'corner' if place == CORNER else 'centre'}{'.down' if down else ''}"
        if mark == '：' and down and place == CENTRE:
            return self.draw(name, centred)
        fitting = next((glyph for glyph in candidates if self.fits(mark, place, glyph, down)), None)
        if fitting or (down and place == CENTRE):
            return self.draw(name, fitting or centred)
        source = centred if down and mark not in STOPS else self.plain[mark]
        dx, dy = self.shift(mark, place, source, down)
        return self.draw(name, source, Transform(dx=self.snapped(dx), dy=self.snapped(dy)))

    def turned(self, across):
        width = self.font['hmtx'][across][0]
        x, y = width / 2, self.top - self.em / 2
        return self.draw('markFF1A.turned.down', across, Transform().translate(x, y).rotate(-1.5707963267948966).translate(-x, -y))

    def apply(self, japanese=None, turned=None):
        font, gsub = self.font, self.font['GSUB'].table
        drawn_as = {mark: next((place for place in (CORNER, CENTRE) if self.fits(mark, place, plain, False)), None) for mark, plain in self.plain.items()}
        forms = {}
        for mark in MARKS:
            centred = forms[mark, CENTRE, False] = self.form(mark, CENTRE)
            forms[mark, CENTRE, True] = self.form(mark, CENTRE, True, centred)
            forms[mark, CORNER, False] = self.form(mark, CORNER)
            forms[mark, CORNER, True] = self.form(mark, CORNER, True, centred)
        colon = self.draw('markFF1A.turned', forms['：', CENTRE, False])
        colon_down = turned or self.turned(colon)
        add_language_systems(gsub)
        purge = set(self.plain.values()) | set((japanese or {}))
        for index in {lookup for record in gsub.FeatureList.FeatureRecord if record.FeatureTag in FORM_FEATURES for lookup in record.Feature.LookupListIndex}:
            for mapping in single_substitutions(gsub, index):
                for glyph in purge & mapping.keys():
                    del mapping[glyph]
        local = {}
        for language in LANGUAGES:
            wanted = {mark: CENTRE if language in TRADITIONAL or (language == JAPANESE and mark not in STOPS) else CORNER for mark in MARKS}
            local[language] = {self.plain[mark]: forms[mark, place, False] for mark, place in wanted.items() if place != drawn_as[mark]}
        local[JAPANESE][self.plain['：']] = colon
        local[JAPANESE].update(japanese or {})
        lookups = {}
        for script, language, system in language_systems(gsub):
            if script in SCRIPTS and language in LANGUAGES:
                key = tuple(sorted(local[language].items()))
                if key not in lookups:
                    lookups[key] = add_lookup(gsub, local[language])
                add_feature(gsub, system, 'locl', lookups[key])
        down = {forms[mark, place, False]: forms[mark, place, True] for mark in MARKS for place in (CORNER, CENTRE)}
        home = drawn_as['。']
        down |= {plain: forms[mark, drawn_as[mark] or home, True] for mark, plain in self.plain.items()}
        down[colon] = colon_down
        for old, new in (japanese or {}).items():
            code = next((mark for mark in STOPS if self.plain[mark] == old), None)
            if code:
                down[new] = forms[code, CORNER, True]
            elif old in self.vertical:
                down[new] = self.vertical[old]
                down[old] = self.vertical[old]
        lookup = add_lookup(gsub, down)
        for record in gsub.ScriptList.ScriptRecord:
            for system in [record.Script.DefaultLangSys, *(other.LangSys for other in record.Script.LangSysRecord)]:
                add_feature(gsub, system, 'vert', lookup)
                add_feature(gsub, system, 'vrt2', lookup)
        sort_features(gsub)
        self.map_selectors(forms)
        return forms

    def map_selectors(self, forms):
        table = next((table for table in self.font['cmap'].tables if table.format == 14), None)
        if table is None:
            from fontTools.ttLib.tables._c_m_a_p import CmapSubtable
            table = CmapSubtable.newSubtable(14)
            table.platformID, table.platEncID, table.language = 0, 5, 0
            table.cmap, table.uvsDict = {}, {}
            self.font['cmap'].tables.insert(0, table)
        for place in (CORNER, CENTRE):
            others = [(code, name) for code, name in table.uvsDict.get(place, []) if chr(code) not in MARKS]
            table.uvsDict[place] = sorted([*others, *((ord(mark), forms[mark, place, False]) for mark in MARKS)])


def outline_key(font, glyphs, glyph, seen):
    if glyph not in seen:
        pen = DecomposingRecordingPen(glyphs)
        glyphs[glyph].draw(pen)
        seen[glyph] = repr((pen.value, font['hmtx'][glyph][0]))
    return seen[glyph]


def separate_lookalikes(font):
    gsub, glyphs, seen = font['GSUB'].table, font.getGlyphSet(), {}
    letters = {code: name for code, name in font.getBestCmap().items() if 0x3400 <= code <= 0xFAFF and chr(code) == normalize('NFC', chr(code))}
    kept = {}
    for script, language, system in language_systems(gsub):
        if script != 'hani':
            continue
        local = substitutions(gsub, system.FeatureIndex, ('locl',))
        shapes = {}
        for code, name in letters.items():
            shapes.setdefault(outline_key(font, glyphs, local.get(name, name), seen), []).append(code)
        for codes in shapes.values():
            if len({outline_key(font, glyphs, letters[code], seen) for code in codes}) < 2:
                continue
            for code in codes:
                if letters[code] in local:
                    kept.setdefault(language.strip(), []).append(code)
    for script, language, system in language_systems(gsub):
        stay = {letters[code] for code in kept.get(language.strip(), ())}
        for index in {lookup for feature in system.FeatureIndex for record in [gsub.FeatureList.FeatureRecord[feature]] if record.FeatureTag == 'locl' for lookup in record.Feature.LookupListIndex}:
            for mapping in single_substitutions(gsub, index):
                for glyph in stay & mapping.keys():
                    del mapping[glyph]
    return {language: ''.join(map(chr, sorted(codes))) for language, codes in kept.items()}


def rename(font, name, change):
    names = font['name']
    old = {number: names.getDebugName(number) or '' for number in (1, 2, 4, 5, 6, 10, 16, 17, 25)}
    family, style = old[16] or old[1], (old[17] or old[2] or 'Regular')
    style = 'Regular' if 'fvar' not in font else style
    compact = name.replace(' ', '')
    prefixes = {old[25], old[6].split('-')[0], family.replace(' ', '')} - {''}
    names.names = [record for record in names.names if record.nameID not in FAMILY_NAMES]
    for record in names.names:
        if record.nameID >= 256:
            text = record.toUnicode()
            if any(text.startswith(prefix) for prefix in prefixes):
                record.string = compact + text[max(len(prefix) for prefix in prefixes if text.startswith(prefix)):]
    postscript = f'{compact}-{style.replace(" ", "")}'
    texts = {1: name if style == 'Regular' else f'{name} {style}', 2: 'Regular', 3: f'{old[5]};CAPY;{postscript}', 4: f'{name} {style}',
             6: postscript, 10: f'{old[10]} {family} changed for Capy Canvas: {change}'.strip()}
    if style != 'Regular':
        texts |= {16: name, 17: style, 25: compact}
    for number, text in texts.items():
        names.setName(text, number, 3, 1, 0x409)
    names.names.sort()

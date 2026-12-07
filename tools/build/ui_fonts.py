import argparse
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[2]
FONTS = ROOT / 'crates/layer-ui-kit/fonts'
CJK_SOURCE = Path('/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc')
CJK_TARGET = FONTS / 'noto-sans-cjk/NotoSansCJK-VF-Subset.otf'
SYMBOLS_SOURCE = Path('/usr/share/fonts/google-noto/NotoSansMath-Regular.ttf')
SYMBOLS_TARGET = FONTS / 'noto-sans-math/NotoSansMath-Subset.ttf'
THAI = FONTS / 'noto-sans-thai/NotoSansThai-VF.ttf'
LANGUAGE_SYSTEMS = {'JAN', 'KOR', 'ZHS', 'ZHT'}
BLOCKS = [(0x1100, 0x11FF), (0x3000, 0x30FF), (0x3100, 0x312F), (0x3130, 0x318F), (0x31F0, 0x31FF), (0xAC00, 0xD7A3), (0xFF00, 0xFFEF)]
FEATURES = ['ccmp', 'locl', 'rvrn', 'calt', 'clig', 'liga', 'rlig', 'kern', 'mark', 'mkmk', 'ljmo', 'vjmo', 'tjmo']


def double_byte(codec, leads, trails, last=None):
    chars = set()
    for lead in leads:
        for trail in trails:
            if last and (lead, trail) > last:
                continue
            try:
                chars.update(bytes([lead, trail]).decode(codec))
            except UnicodeDecodeError:
                pass
    return chars


def catalog_text():
    return {char for catalog in (ROOT / 'assets/locales').glob('*/*.ftl') for char in catalog.read_text(encoding='utf-8')}


def everyday_text():
    rows = range(0xA1, 0xFF)
    chars = double_byte('euc_jp', rows, rows) | double_byte('gb2312', rows, rows) | double_byte('euc_kr', rows, rows)
    chars |= double_byte('big5', range(0xA1, 0xC7), [*range(0x40, 0x7F), *rows], last=(0xC6, 0x7E))
    for low, high in BLOCKS:
        chars.update(map(chr, range(low, high + 1)))
    return chars | catalog_text()


def subset_font(font, chars):
    options = subset.Options()
    options.layout_features = FEATURES
    options.drop_tables += ['vhea', 'vmtx', 'VORG', 'VVAR', 'DSIG', 'BASE', 'MATH']
    options.name_IDs = ['*']
    options.name_languages = ['*']
    options.notdef_outline = True
    subsetter = subset.Subsetter(options)
    mapped = font.getBestCmap()
    subsetter.populate(unicodes=sorted(ord(char) for char in chars if ord(char) in mapped))
    subsetter.subset(font)
    return font


def save(font, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    font.save(target)
    print(f'{target.relative_to(ROOT)}: {target.stat().st_size} bytes')


def main():
    parser = argparse.ArgumentParser(description='Regenerate the bundled CJK and symbol UI font subsets.')
    parser.add_argument('--cjk', type=Path, default=CJK_SOURCE)
    parser.add_argument('--symbols', type=Path, default=SYMBOLS_SOURCE)
    args = parser.parse_args()
    covered = set(TTFont(FONTS / 'adwaita-sans/AdwaitaSans-Regular.ttf').getBestCmap()) | set(TTFont(THAI).getBestCmap())
    cjk = TTFont(args.cjk, fontNumber=0, recalcTimestamp=False)
    for record in cjk['GSUB'].table.ScriptList.ScriptRecord:
        record.Script.LangSysRecord = [system for system in record.Script.LangSysRecord if system.LangSysTag.strip() in LANGUAGE_SYSTEMS]
        record.Script.LangSysCount = len(record.Script.LangSysRecord)
    cjk = subset_font(cjk, {char for char in everyday_text() if ord(char) not in covered})
    save(cjk, CJK_TARGET)
    covered |= set(cjk.getBestCmap())
    save(subset_font(TTFont(args.symbols, recalcTimestamp=False), {char for char in catalog_text() if ord(char) not in covered and char.isprintable()}), SYMBOLS_TARGET)


if __name__ == '__main__':
    main()

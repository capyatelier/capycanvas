import glob, json, os, sys
from collections import defaultdict

HERE = os.path.dirname(os.path.abspath(__file__)) + '/'
for tag in sys.argv[1:]:
    R = [r for f in sorted(glob.glob(f'{HERE}out/{tag}-[0-9]*.json')) for r in json.load(open(f))]
    O = defaultdict(list)
    for r in R:
        O[r['scene'], r['object']].append(r)
    one = sum(r['passed'] for r in R) / len(R)
    print(f"== {tag}: {len(O)} objects, {len(R)} gestures | first gesture right {one:.0%} | right within three {sum(r['later'] for r in R)/len(R):.0%} | wand {sum(r['wand_passed'] for r in R)/len(R):.0%}")
    for kind in dict.fromkeys(r['gesture'] for r in R):
        q = [r for r in R if r['gesture'] == kind]
        print(f"   {kind:14} right {sum(r['passed'] for r in q)/len(q):4.0%}  wand {sum(r['wand_passed'] for r in q)/len(q):4.0%}")
    fails = dict(long=[], few=[], three=[], wand=[])
    for (s, o), q in O.items():
        n, w = sum(r['passed'] for r in q), sum(r['wand_passed'] for r in q)
        cov = ' '.join(f"{r['steps'][0][0]:.2f}" for r in q)
        spl = ' '.join(f"{min(9.99, r['steps'][0][1]):.2f}" for r in q)
        print(f"   {s[:10]:10} {o:22} {n}/7 wand {w}/7 | covered {cov} | spilled {spl}")
        for k, r in enumerate(q):
            if r['missing']:
                print(f"      stroke {k} leaves out {', '.join(r['missing'])}")
        if not q[-1]['passed']:
            fails['long'].append(o)
        if n < 4:
            fails['few'].append(o)
        if not all(r['later'] for r in q):
            fails['three'].append(o)
        if n < w:
            fails['wand'].append(o)
    print('   GATE', 'PASS' if one >= 0.85 and not any(fails.values()) else 'FAIL', {k: len(v) for k, v in fails.items()}, 'long stroke fails:', fails['long'])

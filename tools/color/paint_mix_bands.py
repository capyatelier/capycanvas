"""Usage: python3 tools/color/paint_mix_bands.py path/to/spectral.js"""

import hashlib
import re
import sys

SPECTRAL_JS_SHA256 = "dbaa1a8b44d2c734b48b6d44777b1f182c9740e9220d2cbded02002c8e6d271a"
BAND_EDGES = [0, 1, 10, 12, 14, 20, 22, 27, 38]
PRIMARIES = "WCMYRGB"
XYZ_TO_SRGB = [
    [3.2409699419045226, -1.537383177570094, -0.4986107602930034],
    [-0.9692436362808796, 1.8759675015077202, 0.04155505740717559],
    [0.05563007969699366, -0.20397695888897652, 1.0569715142428786],
]
NUMBER = re.compile(r"-?\d+\.\d+(?:e-?\d+)?|-?\d+e-?\d+")


def numbers(text):
    return [float(x) for x in NUMBER.findall(text)]


def block(source, name):
    start = source.index(f"const {name} = Object.freeze(")
    return source[start:source.index("});", start)]


def load(path):
    raw = open(path, "rb").read()
    digest = hashlib.sha256(raw).hexdigest()
    if digest != SPECTRAL_JS_SHA256:
        sys.exit(f"{path} is not Spectral.js 3.0.0 (SHA-256 {digest})")
    source = raw.decode()
    spectra_text = block(source, "BASE_SPECTRA")
    spectra = {key: numbers(re.search(r"\b" + key + r":\s*\[(.*?)\]", spectra_text, re.S).group(1)) for key in PRIMARIES}
    cmf = numbers(re.search(r"CMF:\s*\[(.*?)\]\s*,?\s*\]", block(source, "CIE"), re.S).group(1))
    return spectra, [cmf[0:38], cmf[38:76], cmf[76:114]]


def reduce(spectra, cmf):
    bands = list(zip(BAND_EDGES[:-1], BAND_EDGES[1:]))
    curves = {key: [sum(values[a:b]) / (b - a) for a, b in bands] for key, values in spectra.items()}
    xyz = [[sum(row[a:b]) for a, b in bands] for row in cmf]
    weights = [[sum(m[j] * xyz[j][band] for j in range(3)) for band in range(len(bands))] for m in XYZ_TO_SRGB]
    weights = [[w / sum(row) for w in row] for row in weights]
    return curves, weights


def rust(curves, weights):
    out = [f"pub const CURVE_{key}: [f64; 8] = [{', '.join(f'{v:.6f}' for v in curves[key])}];" for key in PRIMARIES]
    out += [f"pub const WEIGHT_{c}: [f64; 8] = [{', '.join(f'{v:.6f}' for v in row)}];" for c, row in zip("RGB", weights)]
    return "\n".join(out)


def wgsl(curves, weights):
    vec = lambda values: f"vec4<f32>({', '.join(f'{v:.6f}' for v in values)})"
    out = [f"const PAINT_{key}{half}: vec4<f32> = {vec(curves[key][4 * half:4 * half + 4])};" for key in PRIMARIES for half in (0, 1)]
    out += [f"const PAINT_W{c}{half}: vec4<f32> = {vec(row[4 * half:4 * half + 4])};" for c, row in zip("RGB", weights) for half in (0, 1)]
    return "\n".join(out)


if __name__ == "__main__":
    curves, weights = reduce(*load(sys.argv[1]))
    print(rust(curves, weights))
    print()
    print(wgsl(curves, weights))

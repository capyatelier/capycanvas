"""Usage: python3 tools/color/paint_mix_bands.py path/to/spectral.js"""

import hashlib
import re
import sys
import numpy as np

SPECTRAL_JS_SHA256 = "dbaa1a8b44d2c734b48b6d44777b1f182c9740e9220d2cbded02002c8e6d271a"
REF_BAND_EDGES = [0, 1, 10, 12, 14, 20, 22, 27, 38]
INIT_BAND_EDGES = [0, 10, 14, 20, 22, 38]
PRIMARIES = "WCMYRGB"
LUMA = np.array([0.2126, 0.7152, 0.0722])
FLOOR = 1e-4
XYZ_TO_SRGB = np.array([
    [3.2409699419045226, -1.537383177570094, -0.4986107602930034],
    [-0.9692436362808796, 1.8759675015077202, 0.04155505740717559],
    [0.05563007969699366, -0.20397695888897652, 1.0569715142428786],
])
SRGB_TO_XYZ = np.array([
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
])
D65_WHITE = np.array([0.95047, 1.00000, 1.08883])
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
    spectra = {
        key: np.array(numbers(re.search(r"\b" + key + r":\s*\[(.*?)\]", spectra_text, re.S).group(1)))
        for key in PRIMARIES
    }
    cmf = numbers(re.search(r"CMF:\s*\[(.*?)\]\s*,?\s*\]", block(source, "CIE"), re.S).group(1))
    return spectra, np.array([cmf[0:38], cmf[38:76], cmf[76:114]])


def srgb_to_linear(c):
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def linear_to_lab(rgb):
    t = np.maximum((rgb @ SRGB_TO_XYZ.T) / D65_WHITE, 0.0)
    f = np.where(t > 216.0 / 24389.0, np.cbrt(t), (24389.0 / 27.0 * t + 16.0) / 116.0)
    return np.stack([116.0 * f[..., 1] - 16.0, 500.0 * (f[..., 0] - f[..., 1]), 200.0 * (f[..., 1] - f[..., 2])], axis=-1)


def ciede2000(lab1, lab2):
    L1, a1, b1 = lab1[..., 0], lab1[..., 1], lab1[..., 2]
    L2, a2, b2 = lab2[..., 0], lab2[..., 1], lab2[..., 2]
    Cbar = 0.5 * (np.hypot(a1, b1) + np.hypot(a2, b2))
    Cbar7 = Cbar ** 7
    G = 0.5 * (1.0 - np.sqrt(Cbar7 / (Cbar7 + 25.0 ** 7)))
    a1p, a2p = (1.0 + G) * a1, (1.0 + G) * a2
    C1p, C2p = np.hypot(a1p, b1), np.hypot(a2p, b2)
    h1p = np.degrees(np.arctan2(b1, a1p)) % 360.0
    h2p = np.degrees(np.arctan2(b2, a2p)) % 360.0
    dLp, dCp = L2 - L1, C2p - C1p
    dhp = h2p - h1p
    dhp = np.where(dhp > 180.0, dhp - 360.0, np.where(dhp < -180.0, dhp + 360.0, dhp))
    dhp = np.where((C1p * C2p) == 0.0, 0.0, dhp)
    dHp = 2.0 * np.sqrt(C1p * C2p) * np.sin(np.radians(0.5 * dhp))
    Lbarp, Cbarp = 0.5 * (L1 + L2), 0.5 * (C1p + C2p)
    hsum = h1p + h2p
    hbarp = np.where(
        (C1p * C2p) == 0.0,
        hsum,
        np.where(np.abs(h1p - h2p) <= 180.0, 0.5 * hsum, np.where(hsum < 360.0, 0.5 * (hsum + 360.0), 0.5 * (hsum - 360.0))),
    )
    T = (
        1.0
        - 0.17 * np.cos(np.radians(hbarp - 30.0))
        + 0.24 * np.cos(np.radians(2.0 * hbarp))
        + 0.32 * np.cos(np.radians(3.0 * hbarp + 6.0))
        - 0.20 * np.cos(np.radians(4.0 * hbarp - 63.0))
    )
    dtheta = 30.0 * np.exp(-(((hbarp - 275.0) / 25.0) ** 2))
    Cbarp7 = Cbarp ** 7
    RC = 2.0 * np.sqrt(Cbarp7 / (Cbarp7 + 25.0 ** 7))
    Lm50 = (Lbarp - 50.0) ** 2
    SL = 1.0 + (0.015 * Lm50) / np.sqrt(20.0 + Lm50)
    SC = 1.0 + 0.045 * Cbarp
    SH = 1.0 + 0.015 * Cbarp * T
    RT = -np.sin(np.radians(2.0 * dtheta)) * RC
    return np.sqrt((dLp / SL) ** 2 + (dCp / SC) ** 2 + (dHp / SH) ** 2 + RT * (dCp / SC) * (dHp / SH))


def basis_weights(c):
    c = np.clip(c, 0.0, 1.0)
    r, g, b = c[..., 0], c[..., 1], c[..., 2]
    w = np.minimum(r, np.minimum(g, b))
    r0, g0, b0 = r - w, g - w, b - w
    cy, mg, yl = np.minimum(g0, b0), np.minimum(r0, b0), np.minimum(r0, g0)
    return np.stack([w, cy, mg, yl, r0 - mg - yl, g0 - cy - yl, b0 - cy - mg], axis=-1)


def mix_reference(a, b, t, curves, weights):
    ra = np.clip(basis_weights(a) @ curves, FLOOR, 1.0)
    rb = np.clip(basis_weights(b) @ curves, FLOOR, 1.0)
    ksa, ksb = (1.0 - ra) ** 2 / (2.0 * ra), (1.0 - rb) ** 2 / (2.0 * rb)
    sa, sb = np.maximum(np.clip(a, 0.0, 1.0) @ LUMA, FLOOR), np.maximum(np.clip(b, 0.0, 1.0) @ LUMA, FLOOR)
    wa, wb = (sa * (1.0 - t) ** 2)[..., None], (sb * t ** 2)[..., None]
    tot = wa + wb
    ks = (ksa * wa + ksb * wb) / tot
    refl = 1.0 / (1.0 + ks + np.sqrt(ks * (ks + 2.0)))
    resa, resb = a - ra @ weights.T, b - rb @ weights.T
    return refl @ weights.T + (resa * wa + resb * wb) / tot


def mix_linear(a, b, t, basis, weights):
    acl, bcl = np.clip(a, 0.0, 1.0), np.clip(b, 0.0, 1.0)
    ra_raw, rb_raw = acl @ basis, bcl @ basis
    ra, rb = np.maximum(ra_raw, FLOOR), np.maximum(rb_raw, FLOOR)
    ksa, ksb = 0.5 * (1.0 / ra + ra) - 1.0, 0.5 * (1.0 / rb + rb) - 1.0
    sa, sb = np.maximum(acl @ LUMA, FLOOR), np.maximum(bcl @ LUMA, FLOOR)
    wa, wb = (sa * (1.0 - t) ** 2)[..., None], (sb * t ** 2)[..., None]
    tot = wa + wb
    ks = (ksa * wa + ksb * wb) / tot
    refl = 1.0 / (1.0 + ks + np.sqrt(ks * (ks + 2.0)))
    resa = (a - acl) - np.maximum(FLOOR - ra_raw, 0.0) @ weights.T
    resb = (b - bcl) - np.maximum(FLOOR - rb_raw, 0.0) @ weights.T
    return refl @ weights.T + (resa * wa + resb * wb) / tot


def fit_linear_five_band(spectra, cmf):
    bands = list(zip(REF_BAND_EDGES[:-1], REF_BAND_EDGES[1:]))
    curves = np.array([[np.mean(spectra[key][a:b]) for a, b in bands] for key in PRIMARIES])
    xyz = np.array([[np.sum(cmf[j, a:b]) for a, b in bands] for j in range(3)])
    ref_weights = XYZ_TO_SRGB @ xyz
    ref_weights = ref_weights / np.sum(ref_weights, axis=1, keepdims=True)

    levels = [0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0]
    lattice = np.array([[r, g, b] for r in levels for g in levels for b in levels], dtype=np.float64)
    pairs = [(i, j) for i in range(len(lattice)) for j in range(i + 1, len(lattice)) if (i + j) % 2 == 0]
    ta = np.array([srgb_to_linear(lattice[i]) for i, _ in pairs])
    tb = np.array([srgb_to_linear(lattice[j]) for _, j in pairs])
    shares = (0.25, 0.5, 0.75)
    targets = [linear_to_lab(mix_reference(ta, tb, t, curves, ref_weights)) for t in shares]

    init_bands = list(zip(INIT_BAND_EDGES[:-1], INIT_BAND_EDGES[1:]))
    init_m = np.array([[np.mean(spectra[key][a:b]) for a, b in init_bands] for key in "RGB"])
    init_m = np.clip(init_m, 1e-3, 1.0)
    init_m /= np.sum(init_m, axis=0, keepdims=True)
    x = np.concatenate([np.log(init_m[:2] / init_m[2:3]).reshape(-1), np.zeros(6)])

    def unpack(v):
        logits = np.vstack([v[:10].reshape(2, 5), np.zeros((1, 5))])
        logits -= np.max(logits, axis=0, keepdims=True)
        e = np.exp(logits)
        basis = e / np.sum(e, axis=0, keepdims=True)
        u, s, vt = np.linalg.svd(basis, full_matrices=True)
        weights = (u / s) @ vt[:3, :] + v[10:].reshape(3, 2) @ vt[3:, :]
        return basis, weights

    def residuals(v):
        basis, weights = unpack(v)
        errs = [ciede2000(targets[idx], linear_to_lab(mix_linear(ta, tb, t, basis, weights))) for idx, t in enumerate(shares)]
        errs.append(weights.reshape(-1) * 0.1)
        return np.concatenate(errs)

    lam = 1e-2
    r = residuals(x)
    cost = 0.5 * np.dot(r, r)
    eps = 1e-5
    for _ in range(60):
        jac = np.empty((len(r), len(x)))
        for j in range(len(x)):
            xp = x.copy()
            xp[j] += eps
            jac[:, j] = (residuals(xp) - r) / eps
        hess = jac.T @ jac
        grad = jac.T @ r
        diag = np.maximum(np.diag(hess), 1e-6)
        accepted = False
        for _ in range(8):
            try:
                dx = -np.linalg.solve(hess + lam * np.diag(diag), grad)
            except np.linalg.LinAlgError:
                lam *= 10.0
                continue
            xn = x + dx
            rn = residuals(xn)
            cn = 0.5 * np.dot(rn, rn)
            if cn < cost:
                x, r, cost = xn, rn, cn
                lam = max(lam * 0.4, 1e-6)
                accepted = True
                break
            lam *= 5.0
        if not accepted:
            break

    basis, weights = unpack(x)
    basis = np.round(basis, 7)
    basis[2] = np.round(1.0 - basis[0] - basis[1], 7)
    u, s, vt = np.linalg.svd(basis, full_matrices=True)
    pinv = (u / s) @ vt[:3, :]
    weights = np.round(pinv + ((weights - pinv) @ vt[3:, :].T) @ vt[3:, :], 7)
    return basis, weights


def rust(basis, weights):
    out = [f"pub const BASIS_{c}: [f64; 5] = [{', '.join(f'{v:.7f}' for v in row)}];" for c, row in zip("RGB", basis)]
    out += [f"pub const WEIGHT_{c}: [f64; 5] = [{', '.join(f'{v:.7f}' for v in row)}];" for c, row in zip("RGB", weights)]
    return "\n".join(out)


def wgsl(basis, weights):
    vec = lambda values: f"vec4<f32>({', '.join(f'{v:.7f}' for v in values)})"
    out = []
    for c, row in zip("RGB", basis):
        out.append(f"const PAINT_M{c}0: vec4<f32> = {vec(row[:4])};")
        out.append(f"const PAINT_M{c}1: f32 = {row[4]:.7f};")
    for c, row in zip("RGB", weights):
        out.append(f"const PAINT_W{c}0: vec4<f32> = {vec(row[:4])};")
        out.append(f"const PAINT_W{c}1: f32 = {row[4]:.7f};")
    return "\n".join(out)


if __name__ == "__main__":
    basis, weights = fit_linear_five_band(*load(sys.argv[1]))
    print(rust(basis, weights))
    print()
    print(wgsl(basis, weights))

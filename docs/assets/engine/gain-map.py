import numpy as np

from kit import Svg

WIDTH = 880
OFFSET = 1 / 64
BLOCK = 8
SAMPLES = 120
BASE_STEP = 34 / 255


def srgb_encode(v):
    return np.where(v <= .0031308, 12.92 * v, 1.055 * np.maximum(v, 1e-9) ** (1 / 2.4) - .055)


def srgb_decode(v):
    return np.where(v <= .04045, v / 12.92, ((np.maximum(v, 0) + .055) / 1.055) ** 2.4)


def lossy(code):
    k, n = np.meshgrid(np.arange(BLOCK), np.arange(BLOCK), indexing='ij')
    basis = np.cos(np.pi * (n + .5) * k / BLOCK) * np.where(k == 0, 1 / BLOCK, 2 / BLOCK) ** .5
    steps = BASE_STEP * (1 + np.arange(BLOCK) / 2)
    blocks = code.reshape(-1, BLOCK) @ basis.T
    return np.clip(np.round(np.round(blocks / steps) * steps @ basis * 255) / 255, 0, 1).ravel()


def log_gain(master, base):
    return np.log2((master + OFFSET) / (base + OFFSET))


def through_map(gain):
    low, high = min(gain.min(), 0), max(gain.max(), 0)
    stored = np.round((gain - low) / (high - low) * 255) / 255
    return low + stored * (high - low), low, high


def reconstruct(base, gain):
    return (base + OFFSET) * 2**gain - OFFSET


def trace(points):
    return 'M' + 'L'.join(f'{x:.1f} {y:.1f}' for x, y in points)


def curve():
    s = Svg(WIDTH, 250, 'Gain map', 'Along one row of pixels, the SDR base before and after lossy compression, the gain computed from the decoded base, and the HDR signal rebuilt from both. A gain computed from the original base leaves the compression error in the result.')
    at = np.arange(SAMPLES)
    x = at / (SAMPLES - 1)
    master = .16 + .05 * np.sin(x * 21) + 4.6 * np.exp(-((x - .56) / .13) ** 2) + 1.2 * np.exp(-((x - .84) / .05) ** 2)
    base = master * (1 + master / 6**2) / (1 + master)
    decoded = srgb_decode(lossy(srgb_encode(base)))
    gain, low, high = through_map(log_gain(master, decoded))
    naive, _, _ = through_map(log_gain(master, base))
    rebuilt, uncorrected = reconstruct(decoded, gain), reconstruct(decoded, naive)
    assert np.abs(rebuilt / master - 1).max() < 2 ** ((high - low) / 255) - 1 + OFFSET
    y0, w, h = 222, 232, 158
    cards = (('SDR base', 'decoded', srgb_encode(base), srgb_encode(decoded), 'accent', 0, 1),
             ('Gain', 'log₂', log_gain(master, base), gain, 'hot', low, high),
             ('HDR', 'rebuilt', uncorrected, rebuilt, 'hot', 0, uncorrected.max()))
    for index, (name, more, before, after, tone, bottom, top) in enumerate(cards):
        left = index * 300
        s.rect(left, 0, 280, 250)
        s.head(left + 20, 34, name, more)
        s.path(f'M{left + 24} {y0 - h}V{y0}H{left + 24 + w}', 'mid', width=1.5)
        for values, color, width in ((before, 'mid', 2), (after, tone, 2.5)):
            s.path(trace((left + 24 + w * a, y0 - h * (v - bottom) / (top - bottom)) for a, v in zip(x, values)), color, width=width)
    s.save('gain-map-curve.svg')


curve()

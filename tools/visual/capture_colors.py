import io
import json
import struct
from pathlib import Path

from PIL import Image, ImageCms, ImageOps


srgb = ImageCms.createProfile("sRGB")

def bt709_gamma22(profile):
    if not profile or len(profile) < 132 or profile[36:40] != b"acsp" or profile[16:24] != b"RGB XYZ ":
        return False
    try:
        length, = struct.unpack_from(">I", profile)
        count, = struct.unpack_from(">I", profile, 128)
        if length != len(profile) or count > (length - 132) // 12:
            return False
        tags = {}
        for index in range(count):
            name, offset, size = struct.unpack_from(">4sII", profile, 132 + index * 12)
            if name in tags or offset < 132 + count * 12 or offset % 4 or size < 8 or size > length - offset:
                return False
            tags[name] = profile[offset:offset + size]
        for name in (b"rTRC", b"gTRC", b"bTRC"):
            curve = tags[name]
            if curve[:4] == b"curv" and len(curve) in (14, 16) and struct.unpack_from(">I", curve, 8)[0] == 1:
                if struct.unpack_from(">H", curve, 12)[0] != round(2.2 * 256) or any(curve[14:]):
                    return False
            elif curve[:4] == b"para" and len(curve) == 16 and curve[8:12] == bytes(4):
                if struct.unpack_from(">i", curve, 12)[0] != round(2.2 * 65536):
                    return False
            else:
                return False
        for name, expected in ((b"rXYZ", (0x6FA2, 0x38F5, 0x0390)),
                (b"gXYZ", (0x6299, 0xB785, 0x18DA)), (b"bXYZ", (0x24A0, 0x0F84, 0xB6CF))):
            colorant = tags[name]
            if len(colorant) != 20 or colorant[:4] != b"XYZ " or any(
                    abs(value - target) > 1 for value, target in zip(struct.unpack_from(">3i", colorant, 8), expected)):
                return False
    except (KeyError, struct.error):
        return False
    return True


def embedded_profile(path):
    with Image.open(path) as image:
        return image.info.get("icc_profile")


def _lut(transfer):
    return [round(max(0, min(1, transfer(v / 255))) * 255) for v in range(256)] * 3


def _srgb(linear):
    return 12.92 * linear if linear <= 0.0031308 else 1.055 * linear ** (1 / 2.4) - 0.055


def _linear(value):
    return value / 12.92 if value <= 0.04045 else ((value + 0.055) / 1.055) ** 2.4


def _read_capture(path, paired_profile, native):
    path = Path(path)
    with Image.open(path) as original:
        if native:
            if original.format != "PNG" or original.mode not in ("RGB", "RGBA") or original.is_animated:
                raise ValueError(f"{path.name}: expected one native RGB PNG frame")
            if original.getexif().get(274, 1) != 1:
                raise ValueError(f"{path.name}: native PNG orientation would move captured controls")
        image = ImageOps.exif_transpose(original)
    if image.convert("RGBA").getchannel("A").getextrema() != (255, 255):
        raise ValueError(f"Expected an opaque editor screenshot: {path.name}")
    metadata = path.with_suffix(".json")
    values = json.loads(metadata.read_text()) if metadata.exists() else {}
    if not isinstance(values, dict):
        raise ValueError(f"{path.name}: invalid capture metadata")
    if native and "dimensions" in values and values["dimensions"] != list(image.size):
        raise ValueError(f"{path.name}: color manifest dimensions disagree with PNG")
    declared, encoding = values.get("colorimetry"), values.get("pixel_encoding")
    profile = image.info.get("icc_profile")
    tagged_srgb = "srgb" in image.info
    if "pixel_encoding" in values and encoding != "gamma22-on-srgb":
        raise ValueError(f"{path.name}: unknown pixel encoding")
    if encoding and (profile or (native and tagged_srgb)):
        raise ValueError(f"{path.name}: explicit pixel encoding conflicts with embedded profile")
    transfer = None
    if "colorimetry" in values:
        allowed = (4, 7) if native or encoding else (4,)
        if (not isinstance(declared, dict)
                or any(type(declared.get(k)) is not int for k in ("primaries", "transfer", "matrix", "range"))
                or declared["primaries"] != 1 or declared["matrix"] != 1
                or declared["range"] not in (0, 1) or declared["transfer"] not in allowed):
            raise ValueError(f"{path.name}: invalid capture colorimetry")
        transfer = declared["transfer"]
        if not encoding and not native:
            if not bt709_gamma22(paired_profile) or profile is not None and profile != paired_profile:
                raise ValueError(f"{path.name}: capture declaration and paired ICC profile do not match")
            profile = paired_profile
    raw = image.convert("RGB")
    if native and (transfer is not None or tagged_srgb):
        chroma = image.info.get("chromaticity")
        if chroma and any(abs(a - b) > 0.0002 for a, b in zip(chroma, (.3127,.3290,.640,.330,.300,.600,.150,.060))):
            raise ValueError(f"{path.name}: PNG chromaticities disagree with BT.709 primaries")
        gamma = image.info.get("gamma")
        if gamma is not None and abs(gamma - 1 / 2.2) > 0.0001:
            raise ValueError(f"{path.name}: conflicting PNG gamma declaration")
    if native and tagged_srgb and (transfer == 4 or profile):
        raise ValueError(f"{path.name}: conflicting sRGB and stream or ICC declarations")
    if native and transfer and profile and not (transfer == 4 and bt709_gamma22(profile)):
        raise ValueError(f"{path.name}: stream and embedded ICC declarations disagree or cannot be verified")
    if encoding:
        measured = raw.point(_lut(lambda v: _linear(v) ** (1 / 2.2)))
        description = "declared gamma22-on-srgb; inverse SDR output mapping"
    elif profile:
        try:
            source = ImageCms.ImageCmsProfile(io.BytesIO(profile))
            description = ImageCms.getProfileDescription(source).strip()
            measured = ImageCms.profileToProfile(raw, source, srgb, renderingIntent=ImageCms.Intent.RELATIVE_COLORIMETRIC, outputMode="RGB")
        except (ImageCms.PyCMSError, OSError, ValueError) as exc:
            raise ValueError(f"{path.name}: invalid embedded ICC profile") from exc
        if declared is not None:
            description = f"declared BT.709 gamma 2.2; matched {'embedded' if native else 'paired'} ICC: {description}"
    elif transfer == 4:
        measured = raw.point(_lut(lambda v: _srgb(v ** 2.2)))
        description = "declared BT.709 gamma 2.2 to sRGB"
    elif transfer == 7 or tagged_srgb or not native:
        measured = raw
        description = "declared BT.709 sRGB" if transfer == 7 else "sRGB chunk" if tagged_srgb else "untagged; undeclared; assumed sRGB"
    else:
        raise ValueError(f"{path.name}: missing native color declaration")
    return raw, measured, description


def read_parity_capture(path):
    try:
        return _read_capture(path, None, True)
    except OSError as exc:
        raise ValueError(f"Cannot read native capture {path}: {exc}") from exc


def read(path, paired_profile):
    try:
        _, measured, description = _read_capture(path, paired_profile, False)
        return measured, description
    except (OSError, ValueError) as exc:
        raise SystemExit(f"unsupported encoding: {exc}") from exc

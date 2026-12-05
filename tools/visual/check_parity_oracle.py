"""Verify that a native baseline report detects the reviewed visual differences."""

import argparse
import json
import math
from contextlib import nullcontext
from itertools import groupby
from pathlib import Path

from PIL import Image, ImageStat

from parity_metrics import region_evidence


FIXTURES = Path(__file__).with_name("fixtures") / "parity_owner"


def witness_cases():
    for path in sorted(FIXTURES.glob("[0-9][0-9]-*.json")):
        witness = json.loads(path.read_text())
        features = witness.pop("features")
        for feature in features:
            yield {**witness, **feature, "sheet": path.with_suffix(".webp")}


def open_raster(source):
    return nullcontext(source) if isinstance(source, Image.Image) else Image.open(source)


def detected_landmark(metric, rect):
    if not metric or metric["passed"] or metric.get("exception"):
        return False
    x, y, width, height = rect
    size = metric["tile_logical_px"]
    scale = metric["scale"]
    common_x, common_y, common_right, common_bottom = metric["common_pixels"]
    left = max(x, math.ceil(common_x / scale))
    top = max(y, math.ceil(common_y / scale))
    right = min(x + width, math.floor(common_right / scale))
    bottom = min(y + height, math.floor(common_bottom / scale))
    step = max(1, size // 2)
    for ty in range(top, bottom, step):
        for tx in range(left, right, step):
            tile = [tx, ty, min(size, right - tx), min(size, bottom - ty)]
            evidence = region_evidence(metric, tile)
            if evidence["pixels"] >= metric["minimum_pixels"] and evidence["fraction"] > metric["limit"]:
                return True
    return False


def native_crop(image, bounds, rect, scale):
    x, y, width, height = rect
    left, top = (bounds[0] + x) * scale, (bounds[1] + y) * scale
    box = tuple(round(v) for v in (left, top, left + width * scale, top + height * scale))
    if not (0 <= box[0] < box[2] <= image.width and 0 <= box[1] < box[3] <= image.height):
        raise ValueError("raster probe outside native capture")
    return image.crop(box).convert("RGB")


def channel_range(image):
    return max(hi - lo for lo, hi in image.getextrema())


def glyph_spacing(image, bounds, scale, spec):
    height = spec["band_height"]
    if bounds[3] < height:
        return None
    top = math.floor((bounds[3] - height) / 2)
    band = native_crop(image, bounds, [0, top, bounds[2], height], scale)
    columns = [channel_range(band.crop((x, 0, x + 1, band.height))) >= spec["min_ink_range"]
               for x in range(band.width)]
    strokes = []
    for ink, indices in groupby(range(band.width), key=columns.__getitem__):
        positions = list(indices)
        if ink:
            strokes.append((positions[0], positions[-1] + 1))
    if len(strokes) != spec["glyph_count"]:
        return None
    index = spec["gap_after"] - 1
    start, end = strokes[index][1], strokes[index + 1][0]
    if channel_range(band.crop((start, 0, end, band.height))) > spec["max_gap_range"]:
        return None
    left = strokes[index][0] / scale
    right = strokes[index + 1][1] / scale
    return {"gap": (end - start) / scale, "width": (strokes[-1][1] - strokes[0][0]) / scale,
            "bands": [(start / scale, end / scale) for start, end in strokes],
            "glyph_region": [math.floor(left), top, math.ceil(right) - math.floor(left), height]}


def inspect_raster(probe, record, images, scale):
    host = probe["host"]
    bounds = record.get(probe.get("bounds_from", host) + "_bounds")
    if not bounds or not images or not images.get(host):
        return False
    try:
        with open_raster(images[host]) as image:
            patch = native_crop(image, bounds, probe["rect"], scale)
            span = channel_range(patch)
            if not probe.get("min_range", 0) <= span <= probe.get("max_range", 255):
                return False
            if "reference" in probe:
                ref = native_crop(image, bounds, probe["reference"], scale)
                rise = ImageStat.Stat(patch.convert("L")).mean[0] - ImageStat.Stat(ref.convert("L")).mean[0]
                return probe.get("min_rise", -255) <= rise <= probe.get("max_rise", 255)
            return True
    except (OSError, ValueError):
        return False


def missing_features(case, cell, images=None):
    elements = {element["id"]: element for element in cell["elements"]}
    missing = []
    for name, metrics in case["expected"].items():
        record = elements.get(name, {})
        if record.get("status") != "fail":
            missing.append(f"{name} did not fail")
        else:
            for metric in metrics:
                result = record["metrics"].get(metric)
                if not result or result["passed"] or result.get("exception"):
                    missing.append(f"{name} has no unaccepted {metric} difference")
    for part in case.get("landmarks", []):
        name = part["element"]
        metric = elements.get(name, {}).get("metrics", {}).get("local_fraction")
        if not detected_landmark(metric, part["rect"]):
            missing.append(f"{name} has no localized difference at {part['name']} {part['rect']}")
    for relation in case.get("relations", []):
        first, second = (elements.get(relation[key], {}) for key in ("first", "second"))
        axis = "xywh".index(relation["axis"])
        intervals = []
        for host in ("gtk_bounds", "gpu_bounds"):
            if first.get(host) and second.get(host):
                intervals.append(second[host][axis] - first[host][axis])
        if len(intervals) != 2 or abs(intervals[1] - intervals[0]) < relation["min_delta"]:
            missing.append(f"{relation['name']} has no required {relation['axis']} interval difference ({intervals})")
    for name, expected in case.get("texts", {}).items():
        if elements.get(name, {}).get("text") != expected:
            missing.append(f"{name} does not contain the exact native text {expected}")
    for name, expected in case.get("presence", {}).items():
        metric = elements.get(name, {}).get("metrics", {}).get("presence", {})
        if metric.get("value") != expected:
            missing.append(f"{name} did not report {expected}")
    for probe in case.get("raster", []):
        if not inspect_raster(probe, elements.get(probe["element"], {}), images, case["scale"]):
            missing.append(f"{probe['element']} lacks native pixel evidence of {probe['name']} on {probe['host']}")
    if spacing := case.get("glyph_spacing"):
        item = elements.get(spacing["element"], {})
        measured = {}
        for host, expected in spacing["hosts"].items():
            try:
                path = (images or {}).get(host)
                if not path or not item.get(host + "_bounds"):
                    raise ValueError("Missing native readout bounds or raster")
                with open_raster(path) as image:
                    found = glyph_spacing(image, item[host + "_bounds"], case["scale"], spacing)
            except (OSError, KeyError, TypeError, ValueError):
                found = None
            if found is None or any(found[key] != value for key, value in expected.items()):
                missing.append(f"{spacing['name']} on {host}: expected {expected}, measured {found}")
            else:
                measured[host] = found
        if "gtk" in measured and not detected_landmark(item.get("metrics", {}).get("local_fraction"),
                                                        measured["gtk"]["glyph_region"]):
            missing.append(f"{spacing['name']} has no local difference at the measured glyphs")
    for name in case.get("matched", []):
        item = elements.get(name, {})
        if not item.get("gtk_bounds") or not item.get("gpu_bounds"):
            missing.append(f"{name} was not matched on both hosts")
    for name in case.get("passed", []):
        if elements.get(name, {}).get("status") != "pass":
            missing.append(f"{name} did not pass")
    return missing


def check_report(report, cases):
    cases = list(cases)
    pairs = {(p["workspace"], p["theme"], p["state"], p["scale"]):
             {host: p.get(host + "_png") for host in ("gtk", "gpu")} for p in report.get("pairs", [])}
    messages = []
    successful = True
    for case in cases:
        item, feature = case["oracle_item"], case["feature"]
        for theme in (("dark",) if item == 18 else ("light", "dark")):
            label = f"#{item} {feature} {theme}"
            states = case["states"]
            attempts = []
            for cell in report["elements"]:
                if ((cell["workspace"], cell["theme"], cell.get("scale")) ==
                        (case["workspace"], theme, case["scale"]) and cell["state"] in states):
                    key = (cell["workspace"], theme, cell["state"], cell["scale"])
                    attempts.append((missing_features(case, cell, pairs.get(key)), cell["state"]))
            attempt = min(attempts, key=lambda v: len(v[0])) if attempts else None
            if attempt and not attempt[0]:
                checks = [f"{name} ({', '.join(metrics)})" for name, metrics in case["expected"].items()]
                for field in ("landmarks", "relations", "raster"):
                    checks.extend(check["name"] for check in case.get(field, []))
                if spacing := case.get("glyph_spacing"):
                    checks.append(f"{spacing['name']} {spacing['hosts']}")
                for field in ("matched", "passed", "texts", "presence"):
                    checks.extend(f"{name} {field}" for name in case.get(field, []))
                messages.append(f"DETECTED {label} ({attempt[1]}): " + " · ".join(checks))
            else:
                successful = False
                detail = (f"{attempt[1]}: " + ", ".join(attempt[0]) if attempt
                          else f"no {case['scale']}× cell for " + ", ".join(states))
                messages.append(f"MISSING {label}: {detail}")
    absent = set(range(1, 19)) - {c["oracle_item"] for c in cases}
    if absent:
        messages.append("Missing baseline witnesses for " + ", ".join(str(i) for i in sorted(absent)))
    if not report.get("acquisition", {}).get("complete") or report.get("verdict", {}).get("status") != "fail":
        messages.append("The baseline requires a complete acquisition with a failing visual verdict.")
        successful = False
    return successful and not absent, messages


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="report.json from the native baseline comparison")
    args = parser.parse_args(argv)
    success, messages = check_report(json.loads(args.report.read_text()), witness_cases())
    print("\n".join(messages))
    return 0 if success else 1


if __name__ == "__main__":
    raise SystemExit(main())

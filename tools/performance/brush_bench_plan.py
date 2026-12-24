"""Brush bench plans for the approved sweep."""
import json
import math
import re
from pathlib import Path

from bench import ROOT
from bench_analyze import TIER_RATES
from bench_fixtures import PHOTO_MP

SCHEMA = "capy-brush-bench-plan/0"
SIZES = {
    "low": (4248, 2832, 300),
    "mid": (6000, 4000, 400),
    "high": (7360, 4912, 500),
    "top": (9504, 6336, 600),
}
DEVICES = {
    "tcl": ("android", "low", 60),
    "rubens_t8": ("android", "low", 60),
    "idea_tab": ("android", "low", 90),
    "movinkpad11": ("android", "mid", 90),
    "huion": ("android", "mid", 90),
    "xppen": ("android", "mid", 90),
    "tcl_9491g": ("android", "mid", 60),
    "sm_t878u": ("android", "high", 120),
    "movinkpad14": ("android", "top", 120),
    "note10": ("android", "low", 60),
    "ipad_m4": ("apple", "top", 120),
    "ipad_a10x": ("apple", "mid", 120),
    "ipad_m1": ("apple", "high", 60),
    "iphone11": ("apple", "low", 60),
    "mac_mini": ("macos", "top", 90),
    "windows_laptop": ("windows", "low", 60),
    "surface_pro_11": ("windows", "high", None),
    "linux": ("linux", "top", None),
}
for host in ("movinkpad14", "movinkpad11", "tcl", "mac_mini", "windows_laptop", "linux"):
    DEVICES["chrome_" + host] = ("web", *DEVICES[host][1:])

APPLE_PRODUCTS = {
    "ipad_m4": {"iPad16,3", "iPad16,4", "iPad16,5", "iPad16,6"},
    "ipad_a10x": {"iPad7,1", "iPad7,2", "iPad7,3", "iPad7,4"},
    "ipad_m1": {f"iPad13,{index}" for index in (*range(4, 12), 16, 17)},
    "iphone11": {"iPhone12,1"},
}

FUNCTIONAL_ONLY_DEVICES = {"linux", "chrome_linux"}
PHONES = {"note10", "iphone11"}
DURATIONS = {
    "hatching": 5125,
    "block-in": 6000,
    "long-sweep": 8000,
    "flicks": 2250,
    "rework": 7000,
    "side-shading": 6000,
}
LATENCY_ONLY = {"hatching", "flicks"}
CAPPED_GROUPS = {"Paint", "Oil", "Watercolor", "WetPaint", "Blend", "Effects", "Liquify"}
CAPPED_PRESETS = {"Chamois", "CharcoalPalmRub", "InkWash", "OilStick"}
DEEP_NAMES = (
    "G-Pen", "Wet Ink", "Flooded Reed Pen", "Block Eraser",
    "Pencil", "4H Drafting", "Crayon", "Charcoal",
    "Airbrush", "Spray Can", "Smarden", "Charcoal Dust", "Soft Eraser",
    "Oil Paint", "Bristle Dab", "Double-Loaded Acrylic Flat", "Brightling",
    "Smudge", "Soft Blender", "Textured Blender", "Painterly Blender",
    "Round Watercolor", "Wet Watercolor", "Broad Wash",
    "Wet Blender", "Split Pickup", "Liquify Push", "Liquify Twirl Clockwise",
    "Reconstruct", "Clone Stamp", "Healing Brush", "Spot Healing Brush",
)
LADDER_SIZES = (*[2 ** exponent for exponent in range(6, 13)], 5120, 8192)


def table_body(source, name):
    match = re.search(r"const " + re.escape(name) + r"\s*:[^=]+?=\s*&?\[(.*?)\];", source, re.S)
    if not match:
        raise ValueError(f"Cannot find Rust preset table {name}")
    return match[1]


def brushes(root=ROOT):
    tools = (root / "crates/layer-ui/src/tools.rs").read_text()
    presets = (root / "crates/layer-core/src/presets.rs").read_text()
    enum = re.search(r"enum DefaultBrushPreset\s*\{(.*?)\}", presets, re.S)
    ids = {name: int(identifier) for name, identifier in re.findall(r"(\w+)\s*=\s*(\d+),", enum[1])}
    names = dict(re.findall(r"^(brush-preset-[\w-]+)\s*=\s*(.+)$",
                            (root / "assets/locales/en/tools.ftl").read_text(), re.M))
    retired = set(re.findall(r"DefaultBrushPreset::(\w+)", table_body(tools, "RETIRED_PRESETS")))
    entries = re.findall(r"DefaultBrushPreset::(\w+),\s*MessageId::(BRUSH_PRESET_\w+),\s*ToolGroup::(\w+)",
                         table_body(tools, "PRESETS"))
    if len(entries) != len(ids) or len({preset for preset, _, _ in entries}) != len(entries):
        raise ValueError("Preset enum and UI table disagree")
    return [
        {"brush_id": ids[preset], "brush_name": names[message.lower().replace("_", "-")].strip(),
         "group": group, "capped": group in CAPPED_GROUPS or preset in CAPPED_PRESETS}
        for preset, message, group in entries if preset not in retired
    ]


def eligible(device, kind):
    if kind == "screen":
        return True
    if device in PHONES:
        return False
    return kind != "ladder" or DEVICES[device][1] in ("high", "top")


def make_run(brush, size, gesture, zoom, repeats=3, duration=None):
    return {
        "run": f"{brush['brush_id']}-{size if size is not None else 'default'}-{gesture}-{zoom}",
        "brush_id": brush["brush_id"], "brush_name": brush["brush_name"],
        "size_px": size, "gesture": gesture, "zoom": zoom, "repeats": repeats,
        "duration_ms": duration or DURATIONS[gesture], "rate_row": gesture not in LATENCY_ONLY,
        "detail": False, "profile": False,
    }


def select_named(catalog, names):
    by_name = {brush["brush_name"]: brush for brush in catalog}
    missing = set(names) - by_name.keys()
    if missing:
        raise ValueError(f"Missing named presets: {', '.join(sorted(missing))}")
    return [by_name[name] for name in names]


def make_plan(device, kind, catalog, worst=(), refresh=None):
    if not eligible(device, kind):
        raise ValueError(f"{kind} does not apply to {device}")
    platform, tier, expected_refresh = DEVICES[device]
    width, height, large = SIZES[tier]
    runs = []
    if kind == "sustained":
        for brush in select_named(catalog, ("Pencil", "Oil Paint", "Airbrush")):
            runs.append(make_run(brush, None, "block-in", "fit", repeats=100))
    elif kind == "ladder":
        for size in LADDER_SIZES:
            runs.extend(dict(make_run(brush, size, "long-sweep", "fit", duration=3000), fit_size_px=8192)
                        for brush in catalog)
    else:
        selected = catalog
        if kind == "deep":
            chosen = {brush["brush_id"] for brush in select_named(catalog, DEEP_NAMES)} | set(worst)
            selected = [brush for brush in catalog if brush["brush_id"] in chosen]
        for brush in selected:
            for size in (None, min(large, 512) if brush["capped"] else large):
                for gesture in DURATIONS if kind == "deep" else ("block-in",):
                    runs.append(make_run(brush, size, gesture, "fit"))
                    if kind == "deep" and gesture in ("hatching", "block-in"):
                        runs.append(make_run(brush, size, gesture, 1.0))
    hz = refresh if refresh is not None else expected_refresh
    return {
        "schema": SCHEMA, "name": f"{device}-{kind}", "kind": kind, "device": device, "platform": platform,
        "target_device": device.removeprefix("chrome_"), "tier": tier,
        "profile": False, "detail": False, "refresh_hz": hz, "target_hz": min(TIER_RATES[tier], hz) if hz else TIER_RATES[tier],
        "document": {"kind": "working" if kind == "deep" else "photo", "w": width, "h": height,
                     "path": f"capy-tier-{PHOTO_MP[tier]}mp.jpg"},
        "runs": runs,
    }


def validate_plan(plan, path):
    if not isinstance(plan, dict):
        raise ValueError(f"Plan {path} must be an object")
    required = {"schema", "name", "kind", "device", "platform", "target_device", "tier", "profile", "detail",
                "target_hz", "document", "runs"}
    if missing := required - plan.keys():
        raise ValueError(f"Plan {path} missing {', '.join(sorted(missing))}")
    if plan.get("schema") != SCHEMA or plan.get("kind") not in ("screen", "deep", "ladder", "sustained"):
        raise ValueError(f"Unsupported plan in {path}")
    if plan.get("tier") not in TIER_RATES or plan.get("device") not in DEVICES:
        raise ValueError(f"Unknown device or tier in {path}")
    platform, tier, _ = DEVICES[plan["device"]]
    if plan.get("platform") != platform or plan["tier"] != tier or plan.get("target_device") != plan["device"].removeprefix("chrome_"):
        raise ValueError(f"Plan's device, platform and tier disagree in {path}")
    if not isinstance(plan["name"], str) or not plan["name"] or not all(isinstance(plan[key], bool) for key in ("profile", "detail")):
        raise ValueError(f"Invalid plan name or recording flags in {path}")
    for key in ("refresh_hz", "target_hz"):
        value = plan.get(key)
        if key == "refresh_hz" and value is None:
            continue
        if not isinstance(value, (int, float)) or not math.isfinite(value) or value <= 0:
            raise ValueError(f"Invalid plan {key} in {path}")
    document = plan["document"]
    if (not isinstance(document, dict) or document.get("kind") not in ("blank", "photo", "working")
            or any(not isinstance(document.get(side), int) or document[side] <= 0 for side in ("w", "h"))
            or (document["kind"] != "blank" and not document.get("path"))):
        raise ValueError(f"Invalid document in {path}")
    runs = plan["runs"]
    if not isinstance(runs, list) or not runs or any(not isinstance(run, dict) for run in runs):
        raise ValueError(f"Missing or invalid runs in {path}")
    run_fields = {"run", "brush_id", "brush_name", "size_px", "gesture", "zoom", "repeats", "duration_ms", "rate_row"}
    for run in runs:
        if missing := run_fields - run.keys():
            raise ValueError(f"Run in {path} missing {', '.join(sorted(missing))}")
        if (not isinstance(run["repeats"], int) or run["repeats"] < 1
                or not isinstance(run["duration_ms"], int) or not 0 < run["duration_ms"] <= 30_000):
            raise ValueError(f"Invalid repeats or duration in {run['run']}")
        if (not isinstance(run["brush_id"], int) or run["brush_id"] <= 0 or not isinstance(run["run"], str)
                or not run["run"] or not isinstance(run["brush_name"], str)):
            raise ValueError(f"Invalid brush or run identity in {path}")
        if run["gesture"] not in DURATIONS or not isinstance(run["rate_row"], bool):
            raise ValueError(f"Invalid gesture or rate row in {run['run']}")
        if any(run.get(flag) is not None and not isinstance(run[flag], bool) for flag in ("detail", "profile")):
            raise ValueError(f"Invalid run recording flags in {run['run']}")
        zoom = run["zoom"]
        if zoom != "fit" and (not isinstance(zoom, (int, float)) or not math.isfinite(zoom) or zoom <= 0):
            raise ValueError(f"Invalid zoom in {run['run']}")
        size = run["size_px"]
        if size is not None and (not isinstance(size, (int, float)) or not math.isfinite(size) or size <= 0):
            raise ValueError(f"Invalid brush size in {run['run']}")
    if len({run["run"] for run in runs}) != len(runs):
        raise ValueError(f"Duplicate runs in {path}")
    return plan


def read_plan(path):
    return validate_plan(json.loads(Path(path).read_text()), path)


def write_plan(path, plan):
    path.write_text(json.dumps(plan, indent=2) + "\n")
    return path

#!/usr/bin/env python3
"""Compare Android input and UI journeys on a reserved tablet using SurfaceFlinger presentation timing.

Each version is built with apps/layer-android under its own application ID and installed beside the others, with its storage in a private folder. An unmeasured warm-up
launch of each build opens a default Sketch drawing in that folder, emptied first, creating it with New drawing when the app opens elsewhere, and keeps a copy. Passes run in
mirrored order (A B B A ...), each from a fresh launch of that version's app on the restored copy, and stop unless the app opens on blank paper. The slider journeys take
their controls' places from the accessibility tree of another unmeasured launch, drag back and forth three times after a priming sweep, and stop unless that sweep moves
the thumb and, for the opacity of the top one of 8 painted layers, changes the canvas; its two ends are kept as <step>-low.png and <step>-high.png. SurfaceFlinger's time
stats give the app's busiest layer its displayed frames per second, present-to-present gaps (p99, longest histogram bucket and the count past its last bucket) and
queue-to-present latency, and the display its client-composition frames. Passes land in ~/capy-bench/runs/<run_id>/<device>/<version>/pass-<n>/ beside run.json, with a
launch.png taken before the first input and a menu.png of the open menu; then the shared analyzer prints the comparison, and `bench.py publish RUN_DIR` appends it to the
device's CSV. When it flags a journey regressed or ambiguous, that journey runs again with 6 passes per version as <run_id>-rerun and both comparisons are printed.

  tools/devices/devices.py reserve movinkpad11 --hours 0.6
  python3 tools/performance/bench_android.py run --device movinkpad11 --versions origin/main~3,origin/main [--journeys pen,menu]
  tools/devices/devices.py release movinkpad11

A version is `REF` or `LABEL=REF`; two labels may name one commit. Input goes only to the focused window: before and after every injection the app under test must hold
focus, and the run stops on the first foreground window that is not it. SurfaceFlinger time stats are enabled again when the run ends. The tablet's own display size,
density and font scale are recorded, not changed; overrides make a run diagnostic.
"""
import argparse
import datetime
import functools
import hashlib
import importlib.util
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time
import xml.etree.ElementTree as ElementTree
from collections import Counter, defaultdict
from pathlib import Path

import bench_builds
from bench import parse_versions, pass_order, split
from bench_analyze import TIERS, analyze_run, format_table, reported_metric

TOOLS = Path(__file__).resolve().parent
ROOT = bench_builds.ROOT
DEVICES_TOOL = ROOT / "tools/devices/devices.py"
SCRATCH = bench_builds.SCRATCH / "android"
RUNS = Path.home() / "capy-bench/runs"
ACTIVITY = "art.capycanvas.gpu.GpuActivity"
APK = "apps/layer-android/gpu/build/outputs/apk/debug/gpu-debug.apk"
ABI = "arm64-v8a"
HELPERS = {"pen": "AndroidPenMotion", "touch": "AndroidTouchMotion"}
REMOTE_DEX = "/data/local/tmp/capy-bench-input.dex"
REMOTE_TREE = "/data/local/tmp/capy-bench-ui.xml"
EVIDENCE = "timestats"
HISTOGRAM_TOP_MS = 1000
PASSES = 3
RERUN_PASSES = 6
UNSETTLED = ("regressed", "ambiguous")
JOURNEYS = {"pen": "draw.pen", "hover": "ui.hover", "pan": "nav.pan", "menu": "ui.menu", "size-slider": "ui.size_slider", "layer-opacity": "layers.opacity"}
SLIDERS = {"ui.size_slider": "Brush size", "layers.opacity": "Opacity"}
LAYERS_BUTTON, CREATE_BUTTON = "Layers panel", "Create"
STORAGE, START = "files/capy-bench", "files/capy-bench-start"
TABLET_MIN_DP, TOOLBAR_DP = 600, 32
RAW_FORMATS = (1, 2)
PAPER_MIN, PAPER_WARMTH = 200, 6
STROKE_SECONDS, HOVER_SECONDS, PAN_SECONDS, DRAG_SECONDS = 6, 5, 5, 6
PRIME_SECONDS = 2
DRAGS = 3
LAYERS = 8
LAYER_GROWTH = .12
CHANGED_LEVELS, CHANGED_PIXELS = 24, 40
READY_TIMEOUT_S = 90
READY_MIN_FRAMES = 1
READY_IDLE_FRAMES = 2
READY_IDLE_SECONDS = 2
FOCUS_TRIES = 5
TREE_TRIES = 5
SETTLE_S = 1.5


class Stray(RuntimeError):
    pass


@functools.cache
def load_devices():
    spec = importlib.util.spec_from_file_location("devices", DEVICES_TOOL)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def label_slug(label):
    return re.sub(r"[^a-z0-9]+", "_", label.lower()).strip("_")


def application_ids(base, labels):
    return {label: f"{base}_{label_slug(label)}" for label in labels}


def parse_timestats(text):
    stats = {"client_composition_frames": 0, "layers": {}}
    layer = uid = histogram = None
    for line in map(str.strip, text.splitlines()):
        if histogram is not None:
            if layer is not None:
                layer["histograms"][histogram].update({int(ms): int(count) for ms, count in re.findall(r"(\d+)ms=(\d+)", line)})
            histogram = None
        elif match := re.fullmatch(r"(\w+) histogram is as below:", line):
            histogram = match[1]
        elif match := re.fullmatch(r"uid = (\d+)", line):
            uid = int(match[1])
        elif match := re.fullmatch(r"layerName = (.*)", line):
            layer = stats["layers"].setdefault(match[1], {"uid": uid, "frames": 0, "histograms": defaultdict(Counter)})
        elif layer is None and (match := re.fullmatch(r"clientCompositionFrames = (\d+)", line)):
            stats["client_composition_frames"] = int(match[1])
        elif layer is not None and (match := re.fullmatch(r"totalFrames = (\d+)", line)):
            layer["frames"] += int(match[1])
    return stats


def app_frames(stats, uid):
    return sum(layer["frames"] for layer in stats["layers"].values() if layer["uid"] == uid)


def busiest_layer(stats, uid):
    owned = [layer for layer in stats["layers"].values() if layer["uid"] == uid and layer["frames"]]
    return max(owned, key=lambda layer: layer["frames"], default=None)


def expand(histogram, below=None):
    return [ms for ms, count in sorted(histogram.items()) if below is None or ms < below for _ in range(count)]


def metric(kind, samples):
    return reported_metric(kind, samples, EVIDENCE)


def reported(stats, uid, window_ms=None):
    layer = busiest_layer(stats, uid)
    if layer is None:
        return {}
    posted = expand(layer["histograms"]["post2present"])
    result = {"post_to_present_p50_ms": metric("median", posted), "post_to_present_p99_ms": metric("p99", posted),
              "client_composition_frames": metric("median", [stats["client_composition_frames"]])}
    if window_ms:
        gaps = layer["histograms"]["present2present"]
        populated = [ms for ms, count in gaps.items() if count]
        result["fps"] = metric("ratio", [[layer["frames"], window_ms]])
        result["gap_p99_ms"] = metric("p99", expand(gaps, HISTOGRAM_TOP_MS))
        result["gap_longest_ms"] = metric("median", [max(populated)] if populated else [])
        result["gap_overflow_frames"] = metric("median", [sum(count for ms, count in gaps.items() if ms >= HISTOGRAM_TOP_MS)])
    else:
        result["presented_frames"] = metric("median", [layer["frames"]])
    return result


def pooled(parts):
    return {name: metric | {"samples": [sample for part in parts for sample in part[name]["samples"]]} for name, metric in parts[0].items()}


def parse_marks(text):
    return {name: int(ns) for name, ns in re.findall(r"^(\w+) (\d+)$", text, re.M)}


def focused_package(text):
    match = re.search(r"mCurrentFocus=Window\{\S+ u\d+ ([\w.]+)/", text)
    return match[1] if match else None


def package_uid(text, app_id):
    found = dict(re.findall(r"package:(\S+)\s+uid:(\d+)", text))
    return int(found[app_id]) if app_id in found else None


def png_size(data):
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("screencap did not return a PNG")
    return int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")


def raw_image(data):
    width, height, form = (int.from_bytes(data[at:at + 4], "little") for at in (0, 4, 8))
    if form not in RAW_FORMATS or len(data) < 12 + width * height * 4:
        raise ValueError(f"screencap returned format {form} with {len(data)} bytes for {width}x{height}")
    return width, height, data[len(data) - width * height * 4:]


def pixel(image, x, y):
    width, _, rgba = image
    at = (round(y) * width + round(x)) * 4
    return tuple(rgba[at:at + 3])


def paper(rgb):
    return min(rgb) >= PAPER_MIN and rgb[0] - rgb[2] >= PAPER_WARMTH


def on_paper(image, shape):
    cx, cy, rx, ry = shape["stroke"]
    turns = [2 * math.pi * step / 24 for step in range(24)]
    return all(paper(pixel(image, cx + rx * reach * math.cos(turn), cy + ry * reach * math.sin(turn))) for reach in (0, .5, 1) for turn in turns)


def launch_cover(image, density):
    return len({pixel(image, x, TOOLBAR_DP * density / 160) for x in range(0, image[0], 4)}) == 1


def control_box(tree, label):
    for node in ElementTree.fromstring(tree).iter("node"):
        if label in (node.get("content-desc"), node.get("text")):
            return tuple(map(int, re.findall(r"-?\d+", node.get("bounds"))))
    return None


def middle(box):
    return (box[0] + box[2]) / 2, (box[1] + box[3]) / 2


def slider_ends(box):
    x0, y0, x1, y1 = box
    if y1 - y0 > x1 - x0:
        return ((x0 + x1) / 2, y0 + (y1 - y0) * .8), ((x0 + x1) / 2, y0 + (y1 - y0) * .2)
    return (x0 + (x1 - x0) * .2, (y0 + y1) / 2), (x0 + (x1 - x0) * .8, (y0 + y1) / 2)


def changed(before, after, box):
    x0, y0, x1, y1 = map(round, box)
    return sum(max(abs(a - b) for a, b in zip(pixel(before, x, y), pixel(after, x, y))) >= CHANGED_LEVELS
               for y in range(y0, y1, 2) for x in range(x0, x1, 2)) >= CHANGED_PIXELS


def density_of(text):
    found = dict(re.findall(r"(Physical|Override) density: (\d+)", text))
    return int(found.get("Override", found["Physical"]))


def geometry(width, height, density):
    dp = density / 160
    canvas = {"stroke": (width * .5, height * .55, width * .18, height * .18), "pan": (width * .5, height * .55, width * .08, width * .07)}
    if min(width, height) / dp >= TABLET_MIN_DP:
        return canvas | {"hover": (150 * dp, TOOLBAR_DP * dp, 100 * dp, 6 * dp), "menu": (138 * dp, TOOLBAR_DP * dp)}
    if width > height:
        return canvas | {"hover": (72 * dp, 198 * dp, 3 * dp, 95 * dp), "menu": (72 * dp, 148 * dp)}
    raise SystemExit(f"The phone layout is mapped in landscape only; turn the {width}x{height} phone to landscape")


def numbers(values):
    return " ".join(f"{value:.0f}" for value in values)


def slider_gesture(step, controls):
    low, high = slider_ends(controls[step])
    return {"id": step, "helper": "touch", "arguments": f"drag {numbers(high + low)} {DRAG_SECONDS}", "mark": "drag", "slider": (low, high), "times": DRAGS}


def gestures(shape, journeys=JOURNEYS.values(), controls=None):
    return [gesture for gesture in
            [{"id": "draw.pen", "helper": "pen", "arguments": f"{numbers(shape['stroke'])} stroke 1 {STROKE_SECONDS}", "mark": "stroke", "undo": True},
             {"id": "ui.hover", "helper": "pen", "arguments": f"{numbers(shape['hover'])} hover 1 {HOVER_SECONDS}", "mark": "hover"},
             {"id": "nav.pan", "helper": "touch", "arguments": f"pan {numbers(shape['pan'])} {PAN_SECONDS}", "mark": "pan"},
             {"id": "ui.menu", "helper": "touch", "arguments": f"tap {numbers(shape['menu'])}", "mark": "tap", "screenshot": "menu.png"},
             *(slider_gesture(step, controls) for step in SLIDERS if step in journeys)]
            if gesture["id"] in journeys]


def rerun_journeys(summary, device, passes):
    steps = summary["devices"].get(device, {}).get("steps", {})
    return [name for name, step in JOURNEYS.items() if passes < RERUN_PASSES and step in steps and any(
        result.get("flag") in UNSETTLED for metric in steps[step]["metrics"].values() for result in metric["versions"].values())]


def undo_arguments(shape):
    return f"{numbers(shape['stroke'])} undo"


class Tablet:
    def __init__(self, adb, sleep=time.sleep, clock=time.monotonic):
        self.adb, self.sleep, self.clock = adb, sleep, clock

    def shell(self, command):
        return self.adb("shell", command)

    def timestats(self, *flags):
        return self.shell("dumpsys SurfaceFlinger --timestats " + " ".join(flags))

    def reset_stats(self):
        self.timestats("-enable")
        self.timestats("-clear")

    def read_stats(self):
        return parse_timestats(self.timestats("-dump"))

    def focus(self):
        return focused_package(self.shell("dumpsys window | grep -m1 mCurrentFocus"))

    def require_focus(self, app_id, when):
        package = None
        for _ in range(FOCUS_TRIES):
            package = self.focus()
            if package == app_id:
                return
            if package is not None:
                break
            self.sleep(.3)
        raise Stray(f"Stopping {when}: {package or 'no window'} has focus, not {app_id}")

    def screenshot(self, path):
        data = self.adb("exec-out", "screencap", "-p", binary=True)
        size = png_size(data)
        Path(path).write_bytes(data)
        return size

    def capture(self, app_id, when):
        self.require_focus(app_id, when)
        return raw_image(self.adb("exec-out", "screencap", binary=True))

    def inject(self, app_id, helper, arguments, when):
        self.require_focus(app_id, f"before {when}")
        marks = parse_marks(self.shell(f"CLASSPATH={REMOTE_DEX} app_process /system/bin {HELPERS[helper]} {arguments}"))
        self.require_focus(app_id, f"after {when}")
        return marks

    def control(self, app_id, label):
        for _ in range(TREE_TRIES):
            self.require_focus(app_id, f"finding {label}")
            self.shell(f"uiautomator dump {REMOTE_TREE}")
            box = control_box(self.shell(f"cat {REMOTE_TREE}"), label)
            if box:
                return box
            self.sleep(1)
        raise RuntimeError(f"{app_id} shows no {label} control")

    def launch(self, app_id):
        self.reset_stats()
        output = self.shell(f"am start -W -n {app_id}/{ACTIVITY} --es capy_storage_dir /data/user/0/{app_id}/{STORAGE}")
        if "Status: ok" not in output:
            raise RuntimeError(f"{app_id} did not start: {output.strip()[:300]}")

    def wait_ready(self, uid, app_id):
        presented = idle = 0
        deadline = self.clock() + READY_TIMEOUT_S
        while self.clock() < deadline:
            self.sleep(1)
            frames = app_frames(self.read_stats(), uid)
            self.reset_stats()
            presented += frames
            idle = idle + 1 if frames <= READY_IDLE_FRAMES else 0
            if presented >= READY_MIN_FRAMES and idle >= READY_IDLE_SECONDS:
                return
        raise TimeoutError(f"{app_id} was not idle within {READY_TIMEOUT_S} s ({presented} frames presented)")

    def stop(self, app_id):
        self.shell(f"am force-stop {app_id}")

    def keep_storage(self, app_id):
        self.shell(f"run-as {app_id} sh -c 'rm -rf {START} && cp -a {STORAGE} {START}'")

    def empty_storage(self, app_id):
        self.shell(f"run-as {app_id} rm -rf {STORAGE}")

    def restore_storage(self, app_id):
        self.shell(f"run-as {app_id} sh -c 'rm -rf {STORAGE} && cp -a {START} {STORAGE}'")


def opened(tablet, entry, density):
    tablet.launch(entry["app_id"])
    settled = False
    while not settled:
        tablet.wait_ready(entry["uid"], entry["app_id"])
        image = tablet.capture(entry["app_id"], "after launch")
        settled = not launch_cover(image, density) and app_frames(tablet.read_stats(), entry["uid"]) <= READY_IDLE_FRAMES
    return image, geometry(image[0], image[1], density)


def prepare(tablet, entry, density):
    app_id = entry["app_id"]
    tablet.empty_storage(app_id)
    image, shape = opened(tablet, entry, density)
    if not on_paper(image, shape):
        print(f"creating a Sketch drawing in {app_id}'s private storage", flush=True)
        tablet.inject(app_id, "pen", "0 0 0 0 new", "New drawing")
        create = tablet.control(app_id, CREATE_BUTTON)
        tablet.reset_stats()
        tablet.inject(app_id, "touch", f"tap {numbers(middle(create))}", CREATE_BUTTON)
        tablet.wait_ready(entry["uid"], app_id)
        tablet.stop(app_id)
        image, shape = opened(tablet, entry, density)
        if not on_paper(image, shape):
            raise RuntimeError(f"{app_id} did not reopen its new drawing on blank paper")
    tablet.stop(app_id)
    tablet.keep_storage(app_id)


def locate(tablet, entry, density):
    app_id = entry["app_id"]
    opened(tablet, entry, density)
    controls = {"ui.size_slider": tablet.control(app_id, SLIDERS["ui.size_slider"]), LAYERS_BUTTON: tablet.control(app_id, LAYERS_BUTTON)}
    tablet.inject(app_id, "touch", f"tap {numbers(middle(controls[LAYERS_BUTTON]))}", LAYERS_BUTTON)
    tablet.sleep(SETTLE_S)
    controls["layers.opacity"] = tablet.control(app_id, SLIDERS["layers.opacity"])
    tablet.stop(app_id)
    return controls


def stack_layers(tablet, app_id, shape, controls):
    cx, cy, rx, ry = shape["stroke"]
    low, high = slider_ends(controls["ui.size_slider"])
    tablet.inject(app_id, "touch", f"swipe {numbers(low + high)} {SETTLE_S * 1000:.0f}", "large brush")
    for index in range(LAYERS):
        if index:
            tablet.inject(app_id, "pen", "0 0 0 0 layer", "New layer")
        reach = 1 + index * LAYER_GROWTH
        tablet.inject(app_id, "pen", f"{numbers((cx, cy, rx * reach, ry * reach))} stroke 1 1", f"stroke on layer {index + 1}")
    tablet.inject(app_id, "touch", f"tap {numbers(middle(controls[LAYERS_BUTTON]))}", LAYERS_BUTTON)
    tablet.sleep(SETTLE_S)


def prime_slider(tablet, app_id, gesture, controls, shape, shot_dir):
    step, (low, high) = gesture["id"], gesture["slider"]
    tablet.inject(app_id, "touch", f"tap {numbers(low)}", f"{step} low")
    tablet.sleep(SETTLE_S)
    tablet.screenshot(shot_dir / f"{step}-low.png")
    before = tablet.capture(app_id, f"{step} low")
    tablet.inject(app_id, "touch", f"swipe {numbers(low + high)} {PRIME_SECONDS * 1000}", f"{step} priming drag")
    tablet.sleep(SETTLE_S)
    tablet.screenshot(shot_dir / f"{step}-high.png")
    after = tablet.capture(app_id, f"{step} high")
    if not changed(before, after, controls[step]):
        raise RuntimeError(f"{step} did not move its thumb; see {shot_dir}")
    cx, cy, rx, ry = shape["stroke"]
    if step == "layers.opacity" and not changed(before, after, (cx - rx * 2, cy - ry, cx, cy + ry)):
        raise RuntimeError(f"{step} did not change the canvas; see {shot_dir}")


def measure(tablet, entry, shot_dir, density, journeys=JOURNEYS.values()):
    app_id, uid = entry["app_id"], entry["uid"]
    shot_dir = Path(shot_dir)
    image, shape = opened(tablet, entry, density)
    width, height = tablet.screenshot(shot_dir / "launch.png")
    if not on_paper(image, shape):
        raise RuntimeError(f"{app_id} did not open on blank paper; see {shot_dir / 'launch.png'}")
    tablet.inject(app_id, "pen", f"{numbers(shape['stroke'])} stroke 1 {PRIME_SECONDS}", "priming stroke")
    tablet.sleep(1)
    tablet.inject(app_id, "pen", undo_arguments(shape), "priming undo")
    tablet.sleep(2)
    steps = []
    for gesture in gestures(shape, journeys, entry.get("controls")):
        if gesture["id"] == "layers.opacity":
            stack_layers(tablet, app_id, shape, entry["controls"])
        if gesture.get("slider"):
            prime_slider(tablet, app_id, gesture, entry["controls"], shape, shot_dir)
        spans, parts = [], []
        for _ in range(gesture.get("times", 1)):
            tablet.reset_stats()
            marks = tablet.inject(app_id, gesture["helper"], gesture["arguments"], gesture["id"])
            begin, end = marks.get(f"{gesture['mark']}_start"), marks.get(f"{gesture['mark']}_end")
            if gesture.get("screenshot"):
                tablet.sleep(SETTLE_S)
                tablet.screenshot(shot_dir / gesture["screenshot"])
                tablet.inject(app_id, gesture["helper"], gesture["arguments"], f"{gesture['id']} close")
                tablet.sleep(1)
            if begin is None or end is None:
                raise RuntimeError(f"{gesture['id']} reported no start and end marks")
            spans.append((begin, end))
            parts.append(reported(tablet.read_stats(), uid, None if gesture.get("screenshot") else (end - begin) / 1e6))
        steps.append({"id": gesture["id"], "status": "ok", "begin_ns": spans[0][0], "end_ns": spans[-1][1], "reported": pooled(parts)})
        if gesture.get("undo"):
            tablet.sleep(1)
            tablet.inject(app_id, "pen", undo_arguments(shape), "undo")
            tablet.sleep(2)
    return steps, (width, height)


def thermal_status(tablet):
    status = re.search(r"Thermal Status: (\d+)", tablet.shell("dumpsys thermalservice | grep 'Thermal Status'"))
    return int(status[1]) if status else None


def display_state(tablet):
    size, density = tablet.shell("wm size"), tablet.shell("wm density")
    scale = tablet.shell("settings get system font_scale").strip()
    return {"wm_size": size.strip(), "wm_density": density.strip(), "font_scale": scale, "density": density_of(density),
            "overrides": "Override" in size + density or scale not in ("null", "", "1", "1.0"),
            "thermal_status": thermal_status(tablet)}


def owned(app_id, base):
    if not app_id.startswith(base + "_"):
        raise SystemExit(f"{app_id} is not under this session's application ID {base}; refusing to touch it")


def session(adb, record, device_dir, base, sleep=time.sleep, clock=time.monotonic):
    tablet = Tablet(adb, sleep, clock)
    entries = record["entries"]
    for entry in entries.values():
        owned(entry["app_id"], base)
    tier, hz = TIERS[record["device"]]
    state = display_state(tablet)
    print(f"display {state['wm_size']}; {state['wm_density']}; font scale {state['font_scale']}; thermal status {state['thermal_status']}"
          + ("; OVERRIDES SET, this run is diagnostic" if state["overrides"] else ""), flush=True)
    try:
        for entry in entries.values():
            adb("install", "-r", "-g", "--no-incremental", entry["apk"])
            sleep(3)
            entry["uid"] = package_uid(tablet.shell(f"pm list packages -U {entry['app_id']}"), entry["app_id"])
            if entry["uid"] is None:
                raise RuntimeError(f"{entry['app_id']} did not install")
        adb("push", record["dex"], REMOTE_DEX)
        for entry in entries.values():
            tablet.stop(entry["app_id"])
        for entry in entries.values():
            print(f"warm-up launch of {entry['label']}", flush=True)
            prepare(tablet, entry, state["density"])
            if set(SLIDERS) & set(record["journeys"]):
                entry["controls"] = locate(tablet, entry, state["density"])
        for order in record["order"]:
            entry = entries[order["version"]]
            out = Path(device_dir) / entry["label"] / f"pass-{order['pass']}"
            out.mkdir(parents=True, exist_ok=True)
            for other in entries.values():
                tablet.stop(other["app_id"])
            tablet.restore_storage(entry["app_id"])
            sleep(1)
            print(f"{entry['label']} pass {order['pass']}", flush=True)
            thermal = thermal_status(tablet)
            steps, size = measure(tablet, entry, out, state["density"], record["journeys"])
            (out / "pass.json").write_text(json.dumps(
                {"host": "android", "device": record["device"], "commit": entry["commit"], "build": entry["apk_sha256"][:12], "app_id": entry["app_id"],
                 "tier": tier, "refresh_hz": hz, "pass": order["pass"], "cold": False, "frames_evidence": EVIDENCE, "display": state,
                 "thermal_status": [thermal, thermal_status(tablet)],
                 "screen": list(size), "steps": steps}, indent=1) + "\n")
            tablet.stop(entry["app_id"])
    finally:
        tablet.timestats("-enable")
        for entry in entries.values():
            tablet.stop(entry["app_id"])
        if not record["keep_installed"]:
            for entry in entries.values():
                adb("uninstall", entry["app_id"], check=False)
        adb("shell", f"rm -f {REMOTE_DEX} {REMOTE_TREE}", check=False)


def real_adb(*args, binary=False, check=True):
    result = subprocess.run([load_devices().adb(), *args], capture_output=True, text=not binary)
    if check and result.returncode:
        raise RuntimeError(f"adb {' '.join(args)[:120]} failed: {(result.stderr if not binary else result.stderr.decode(errors='replace')).strip()[:300]}")
    return result.stdout


def helper_dex(scratch=SCRATCH):
    sources = [TOOLS / f"{name}.java" for name in HELPERS.values()]
    digest = hashlib.sha256(b"".join(path.read_bytes() for path in sources)).hexdigest()[:12]
    directory = scratch / "helpers" / digest
    dex = directory / "classes.dex"
    if not dex.exists():
        sdk = Path(os.environ.get("ANDROID_HOME") or Path.home() / "Android/Sdk")
        android_jar, d8 = sorted(sdk.glob("platforms/android-*/android.jar"))[-1], sorted(sdk.glob("build-tools/*/d8"))[-1]
        classes = directory / "classes"
        classes.mkdir(parents=True, exist_ok=True)
        subprocess.run(["javac", "--release", "8", "-Xlint:-options", "-cp", str(android_jar), "-d", str(classes), *map(str, sources)], check=True)
        subprocess.run([str(d8), "--lib", str(android_jar), "--output", str(directory), *map(str, classes.rglob("*.class"))], check=True)
    return dex


def build(spec, app_id, scratch=SCRATCH, run=subprocess.run):
    target = bench_builds.resolve(spec["ref"])
    tree = bench_builds.source_tree(target)
    apk, record_path = scratch / "apk" / f"{app_id}.apk", scratch / "apk" / f"{app_id}.json"
    if apk.exists() and record_path.exists() and json.loads(record_path.read_text())["commit"] == target["commit"]:
        print(f"cached {app_id}: {apk}", flush=True)
        return {"commit": target["commit"], "apk": str(apk), "apk_sha256": bench_builds.sha256(apk)}
    sdk = Path(os.environ.get("ANDROID_HOME") or Path.home() / "Android/Sdk")
    ndk = os.environ.get("ANDROID_NDK_HOME") or str(sorted((sdk / "ndk").glob("*"))[-1])
    log = scratch / "build" / f"{app_id}.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    print(f"building {app_id} from {target['commit'][:9]}; log: {log}", flush=True)
    with log.open("w") as stream:
        code = run(["./gradlew", ":gpu:assembleDebug", f"-PcapyAbi={ABI}", f"-PcapyApplicationId={app_id}", f"-PcapyAppLabel={spec['label'] or target['label']}"],
                   cwd=tree / "apps/layer-android", stdout=stream, stderr=subprocess.STDOUT,
                   env=dict(os.environ, ANDROID_HOME=str(sdk), ANDROID_NDK_HOME=ndk, CARGO_TERM_COLOR="never",
                            CARGO_TARGET_DIR=str(scratch / "cargo" / target["label"]))).returncode
    if code:
        raise SystemExit(f"Build of {app_id} failed; see {log}")
    apk.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(tree / APK, apk)
    record_path.write_text(json.dumps({"commit": target["commit"]}) + "\n")
    return {"commit": target["commit"], "apk": str(apk), "apk_sha256": bench_builds.sha256(apk)}


def start(args):
    if args.device not in TIERS:
        raise SystemExit(f"Unknown tablet {args.device}; add it to TIERS in bench_analyze.py")
    specs = parse_versions(args.versions)
    labels = [spec["label"] or bench_builds.resolve(spec["ref"])["label"] for spec in specs]
    if len(set(labels)) != len(labels) or len(labels) < 2:
        raise SystemExit("Give at least two versions with distinct labels")
    devices = load_devices()
    base = devices.application_id(devices.default_owner())
    ids = application_ids(base, labels)
    entries = {}
    for spec, label in zip(specs, labels):
        entries[label] = dict(label=label, ref=spec["ref"], app_id=ids[label], **build(spec, ids[label]))
    record = {"schema": 1, "host": "android", "device": args.device, "versions": labels, "devices": {args.device: {}},
              "entries": entries, "dex": str(helper_dex()), "keep_installed": args.keep_installed, "base": base, "date": datetime.date.today().isoformat()}
    code, summary = bench(record, args.run_id, args.journeys, args.passes)
    rerun = rerun_journeys(summary, args.device, args.passes)
    if code or not rerun:
        return code
    print(f"{', '.join(rerun)} flagged regressed or ambiguous; running again with {RERUN_PASSES} passes per version", flush=True)
    return bench(record, f"{args.run_id}-rerun", rerun, RERUN_PASSES)[0]


def bench(record, run_id, journeys, passes):
    run_dir = RUNS / run_id
    (run_dir / record["device"]).mkdir(parents=True, exist_ok=True)
    record = record | {"run_id": run_id, "journeys": [JOURNEYS[name] for name in journeys],
                       "order": pass_order(record["versions"], passes, quick=True)}
    (run_dir / "run.json").write_text(json.dumps(record, indent=2) + "\n")
    print(f"{run_dir}: {len(record['order'])} passes of {', '.join(journeys)} on {record['device']}", flush=True)
    code = subprocess.run([sys.executable, DEVICES_TOOL, "run", record["device"], "--", sys.executable, str(Path(__file__).resolve()), "session",
                           str(run_dir)]).returncode
    summary = analyze_run(run_dir)
    print(format_table(summary), flush=True)
    return code, summary


def run_session(args):
    if not os.environ.get("ANDROID_SERIAL"):
        raise SystemExit("bench_android.py session runs inside tools/devices/devices.py run")
    run_dir = Path(args.run_dir)
    record = json.loads((run_dir / "run.json").read_text())
    try:
        session(real_adb, record, run_dir / record["device"], record["base"])
    except Stray as error:
        raise SystemExit(str(error))
    return 0


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")
    command = commands.add_parser("run", help="build the versions, then measure them in mirrored passes on a reserved tablet and analyze")
    command.add_argument("--device", required=True, help="devices.py tablet name")
    command.add_argument("--versions", required=True, help="comma-separated REF or LABEL=REF, first is the baseline")
    command.add_argument("--passes", type=int, default=PASSES, help=f"passes per version (default {PASSES})")
    command.add_argument("--journeys", type=split, default=list(JOURNEYS), help=f"comma-separated subset of {','.join(JOURNEYS)} (default all)")
    command.add_argument("--run-id", default=datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    command.add_argument("--keep-installed", action="store_true", help="leave this session's own application IDs installed")
    command = commands.add_parser("session", help=argparse.SUPPRESS)
    command.add_argument("run_dir")
    args = parser.parse_args(argv)
    if args.command == "run" and args.passes < 1:
        parser.error("--passes must be at least 1")
    if args.command == "run" and (not args.journeys or set(args.journeys) - set(JOURNEYS)):
        parser.error(f"--journeys takes names from {','.join(JOURNEYS)}")
    return args


if __name__ == "__main__":
    args = parse()
    raise SystemExit(start(args) if args.command == "run" else run_session(args))

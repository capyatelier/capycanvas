#!/usr/bin/env python3
import argparse
import collections
from dataclasses import asdict, dataclass
import datetime
import fcntl
import json
import math
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import uuid
import numpy as np
from PIL import Image, ImageChops, ImageDraw

from parity_a11y import (
    a11y_completeness,
    center_of,
    normalize_role,
    rect_contains_point,
    select_node,
    valid_bounds,
)

ROOT = Path(__file__).resolve().parents[2]
A11Y_HELPER = Path(__file__).with_name("parity_a11y.py")
DEFAULT_FIXTURE = Path("/home/babymastodon/capy-bench/photos/capy-tier-12mp.jpg")
DEFAULT_GPU_LOCK = Path("/mnt/localssd/capycanvas7-gpu-validation.lock")
DEFAULT_SIZE = "1280x800"
DEFAULT_SCALE = 1
DEFAULT_THEMES = ("light", "dark")
DEFAULT_HOSTS = ("gtk", "gpu")
DEFAULT_STATES = (
    "default",
    "hovered",
    "pressed",
    "blend-menu-open",
    "rename-editor",
)
VALID_THEMES = ("light", "dark")
VALID_HOSTS = ("gtk", "gpu")
STATE_SLUG_RE = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")

STRIPPED_ENV_PREFIXES = (
    "CAPY_",
    "LAYER_",
    "WAYLAND_",
    "XDG_",
    "IBUS_",
    "DBUS_",
    "GDK_",
    "GTK_",
    "GSK_",
    "__GL_",
)
STRIPPED_ENV_EXACT = frozenset({"DISPLAY", "AT_SPI_BUS_ADDRESS"})

NON_ACTIONABLE_ROLES = frozenset(
    {
        "",
        "application",
        "frame",
        "window",
        "panel",
        "filler",
        "unknown",
        "section",
        "label",
        "static",
        "redundant object",
        "grouping",
        "image",
        "scroll pane",
        "scroll bar",
        "separator",
        "tablist",
        "list",
    }
)

SEMANTIC_CONTROL_ALIASES = {
    ("blend mode", "button"): ("layer blend mode", "button"),
    ("blend mode", "combobox"): ("layer blend mode", "button"),
    ("layer blend mode", "combobox"): ("layer blend mode", "button"),
    ("hide layer", "button"): ("layer visibility", "button"),
    ("show layer", "button"): ("layer visibility", "button"),
    ("visibility", "button"): ("layer visibility", "button"),
    ("select layer without changing drawing target", "button"): ("layer selection toggle", "button"),
    ("selected", "button"): ("layer selection toggle", "button"),
}

ID_TO_SEMANTIC_KEY = {
    "layer-blend": ("layer blend mode", "button"),
    "layer-blend-mode": ("layer blend mode", "button"),
    "layer-new": ("new layer", "button"),
    "layer-delete": ("delete selected layers", "button"),
    "layer-opacity-slider": ("opacity", "slider"),
}

KNOWN_CURSOR_NAMES = frozenset(
    {
        "default",
        "none",
        "pointer",
        "text",
        "crosshair",
        "grab",
        "grabbing",
        "move",
        "zoom-in",
        "zoom-out",
        "col-resize",
        "row-resize",
        "ew-resize",
        "ns-resize",
        "nwse-resize",
        "nesw-resize",
        "n-resize",
        "s-resize",
        "e-resize",
        "w-resize",
        "ne-resize",
        "nw-resize",
        "se-resize",
        "sw-resize",
        "not-allowed",
        "all-scroll",
        "context-menu",
        "help",
        "progress",
        "wait",
        "cell",
        "copy",
        "alias",
        "no-drop",
    }
)

CURSOR_ALIASES = {
    "left_ptr": "default",
    "arrow": "default",
    "top_left_arrow": "default",
    "hand": "pointer",
    "hand1": "pointer",
    "hand2": "pointer",
    "xterm": "text",
    "ibeam": "text",
    "blank": "none",
    "invisible": "none",
    "fleur": "move",
    "sb_h_double_arrow": "ew-resize",
    "sb_v_double_arrow": "ns-resize",
    "watch": "wait",
    "forbidden": "not-allowed",
    "crossed_circle": "not-allowed",
}


@dataclass(frozen=True)
class StateSpec:
    name: str
    description: str
    panel: str
    action: str
    target_query: str
    fallback_target: str | None = None
    expected_cursor: str | None = None
    compare_against_default: bool = False
    popup_region: str | None = None
    input_region: str | None = None
    group: str = "layers"
    setup: str = ""
    verify_query: str = ""
    cleanup: str = ""
    numeric: bool = False


STATE_SPECS = {
    spec.name: spec
    for spec in (
        StateSpec(
            name="default",
            description="Layers panel open on matched fixture with neutral pointer",
            panel="Layers",
            action="idle",
            target_query="layers-panel",
            expected_cursor="none",
        ),
        StateSpec(
            name="hovered",
            description="Pointer hovering Layers blend selector",
            panel="Layers",
            action="hover",
            target_query="layer-blend",
            expected_cursor="default",
            compare_against_default=True,
        ),
        StateSpec(
            name="pressed",
            description="Primary pointer button pressed on Layers blend selector",
            panel="Layers",
            action="press",
            target_query="layer-blend",
            expected_cursor="default",
            compare_against_default=True,
        ),
        StateSpec(
            name="blend-menu-open",
            description="Layers blend-mode popup menu open",
            panel="Layers",
            action="click_open_menu",
            target_query="layer-blend",
            expected_cursor="default",
            popup_region="blend-menu",
        ),
        StateSpec(
            name="rename-editor",
            description="Layers inline rename editor open on active layer",
            panel="Layers",
            action="double_click_rename",
            target_query="active-layer-name",
            expected_cursor="text",
            input_region="rename-entry",
        ),
        StateSpec(
            name="hovered-layer-row",
            description="Pointer hovering active layer row in Layers panel",
            panel="Layers",
            action="hover",
            target_query="active-layer-row",
            expected_cursor="default",
            compare_against_default=True,
        ),
        StateSpec(
            name="pressed-layer-row",
            description="Primary pointer button pressed on active layer row",
            panel="Layers",
            action="press",
            target_query="active-layer-row",
            expected_cursor="default",
            compare_against_default=True,
        ),
    )
}


def journey_state(group, name, query, action, *, setup="", verify="", cleanup="", numeric=False, cursor=None, popup=False):
    return StateSpec(name=name, description=name.replace("-", " "), panel="", action=action,
                     target_query=query, expected_cursor=cursor, popup_region=verify if popup else None,
                     group=group, setup=setup, verify_query=verify, cleanup=cleanup, numeric=numeric)


for spec in (
    journey_state("p3", "header-menu", "button:File", "menu", verify="popup:File", cleanup="escape", cursor="default", popup=True),
    journey_state("p3", "header-menu-switch-edit", "button:Edit", "switch-menu", setup="click:button:File", verify="popup:Edit", cleanup="escape", cursor="default", popup=True),
    journey_state("p3", "hover-header-tool", "header-zen", "hover", cursor="default"),
    journey_state("p3", "tooltip-pen", "tool-pen", "tooltip", verify="tooltip:Pen (P)", cursor="default", popup=True),
    journey_state("p3", "tooltip-zen", "header-zen", "tooltip", verify="tooltip:Zen mode (Tab)", cursor="default", popup=True),
    journey_state("p3", "fullscreen-status", "system-clock", "view", setup="key:fullscreen", cleanup="fullscreen", cursor="none"),
    journey_state("p3", "action-bar", "canvas-action-bar", "view", setup="click:tool-lasso|key:select-all", cleanup="click:button:Deselect pixels", cursor="none"),
    journey_state("p3", "close-confirm-dialog", "close-confirm-dialog", "view", setup="key:close-document", cleanup="click:button:Cancel"),
    journey_state("p3", "document-two-tabs", "document-tabs", "view", setup="open-second:", cursor="none"),
    journey_state("p3", "document-tab-hover", "previous-document-tab", "hover", setup="open-second:"),
    journey_state("p3", "document-tab-press", "previous-document-tab", "press", setup="open-second:"),
    journey_state("p3", "press-header-tool", "header-zen", "press", cleanup="escape", cursor="default"),
    journey_state("p4", "hover-tab", "tab:Layers", "hover", cursor="default"),
    journey_state("p4", "press-tab", "tab:Layers", "press", cursor="default"),
    journey_state("p4", "cursor-panel-edge", "dock-right-edge", "hover", cursor="col-resize"),
    journey_state("p4", "cursor-grip", "layers-grip", "hover", cursor="grab"),
    journey_state("p4", "collapsed-columns", "rail:Layers", "view", cursor="none"),
    journey_state("p4", "bubbles", "native-bubble", "view", setup="ensure-bubble:button:G-Pen", cursor="none"),
    journey_state("p4", "hover-bubble", "native-bubble", "hover", setup="ensure-bubble:button:G-Pen"),
    journey_state("p4", "press-bubble", "native-bubble", "press", setup="ensure-bubble:button:G-Pen"),
    journey_state("p4", "drawer", "rail:Layers", "click", setup="enable-drawer:rail-empty:Layers", verify="native-drawer", cleanup="escape"),
    journey_state("p5", "hover-slider", "horizontal-size", "hover", setup="click:tab:Tool", numeric=True),
    journey_state("p5", "press-slider", "horizontal-size", "press", setup="click:tab:Tool", numeric=True),
    journey_state("p5", "slider-mid-drag", "horizontal-size", "drag-size", setup="click:tab:Tool", numeric=True),
    journey_state("p5", "hover-number", "size-readout", "hover", setup="click:tab:Tool", cursor="ns-resize", numeric=True),
    journey_state("p5", "press-number", "size-readout", "press", setup="click:tab:Tool", cleanup="escape", cursor="ns-resize", numeric=True),
    journey_state("p5", "number-mid-scrub", "size-readout", "scrub-size", setup="click:tab:Tool", cursor="ns-resize", numeric=True),
    journey_state("p5", "hover-toolbar-size", "vertical-size", "hover", numeric=True),
    journey_state("p5", "press-toolbar-size", "vertical-size", "press", numeric=True),
    journey_state("p5", "hover-swatch", "button:Foreground color", "hover", setup="click:tab:Color"),
    journey_state("p5", "press-swatch", "button:Foreground color", "press", setup="click:tab:Color", cleanup="escape"),
    journey_state("p5", "scrolled-list", "brushes-list", "wheel", setup="click:tab:Tool Set"),
):
    STATE_SPECS[spec.name] = spec

for slug, tab, marker in (
    ("brushes", "Tool Set", "G-Pen"), ("tool-settings", "Tool", "Brush size"),
    ("color", "Color", "Foreground color"), ("palettes", "Palettes", "Expand color history"),
    ("properties", "Properties", "Opacity"), ("navigator", "Navigator", "Zoom in"),
    ("proof", "Proof", "Off"), ("stats", "Diagnostics", "FPS"),
    ("sizes", "Brush size", "0.7 px"), ("adjustments", "Filters", "All filters"),
    ("histogram", "Histogram", "Log counts"), ("waveform", "Waveform", "Log counts"),
    ("filter-types", "Filter Type", "All filters"),
):
    commands = {"histogram": "Show Histogram", "waveform": "Show Waveform", "filter-types": "Filter Type toolbar"}
    setup = f"show-panel:{tab}/{commands[slug]}" if slug in commands else f"click:tab:{tab}"
    spec = journey_state("p6", f"panel-{slug}", f"panel:{tab}/{marker}", "view", setup=setup, cursor="none")
    STATE_SPECS[spec.name] = spec

STATE_GROUPS = {"layers": tuple(DEFAULT_STATES) + ("hovered-layer-row", "pressed-layer-row")}
for group in ("p3", "p4", "p5", "p6"):
    STATE_GROUPS[group] = tuple(spec.name for spec in STATE_SPECS.values() if spec.group == group)


def journey_environment(states):
    return "\n".join("\t".join((spec.name, spec.setup, spec.target_query, spec.action, spec.verify_query,
                                     spec.cleanup, "1" if spec.numeric else "0"))
                      for name in states if (spec := STATE_SPECS[name]).group != "layers")


def generate_run_id():
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    return f"run-{stamp}-{uuid.uuid4().hex[:8]}"


def parse_size(raw):
    if not isinstance(raw, str) or "x" not in raw:
        raise ValueError(f"Expected WIDTHxHEIGHT, got: {raw!r}")
    left, right = raw.split("x", 1)
    try:
        width, height = int(left), int(right)
    except ValueError as err:
        raise ValueError(f"Invalid size dimensions: {raw!r}") from err
    if not (320 <= width <= 4096 and 240 <= height <= 4096):
        raise ValueError(f"Window size out of supported range 320..4096 x 240..4096: {width}x{height}")
    return width, height


def validate_scale(scale):
    if not isinstance(scale, int) or isinstance(scale, bool) or not 1 <= scale <= 4:
        raise ValueError(f"Scale must be an integer 1..4, got: {scale!r}")
    return scale


def _split_csv(raw):
    if isinstance(raw, str):
        return [item.strip() for item in raw.split(",") if item.strip()]
    return [str(item).strip() for item in raw if str(item).strip()]


def resolve_states(raw):
    names = _split_csv(raw)
    if not names:
        raise ValueError("At least one state must be selected")
    resolved = []
    seen = set()
    for name in names:
        if not STATE_SLUG_RE.fullmatch(name):
            raise ValueError(f"Invalid state slug: {name!r}")
        if name not in STATE_SPECS:
            known = ", ".join(sorted(STATE_SPECS))
            raise ValueError(f"Unknown state {name!r}; available: {known}")
        if name not in seen:
            seen.add(name)
            resolved.append(STATE_SPECS[name])
    if any(s.compare_against_default for s in resolved):
        resolved = [STATE_SPECS["default"]] + [s for s in resolved if s.name != "default"]
    return resolved


def resolve_themes(raw):
    themes = _split_csv(raw)
    if not themes:
        raise ValueError("At least one theme must be selected")
    out = []
    for theme in themes:
        if theme not in VALID_THEMES:
            raise ValueError(f"Unknown theme {theme!r}; expected light or dark")
        if theme not in out:
            out.append(theme)
    return out


def resolve_hosts(raw):
    hosts = _split_csv(raw)
    if not hosts:
        raise ValueError("At least one host must be selected")
    out = []
    for host in hosts:
        if host not in VALID_HOSTS:
            raise ValueError(f"Unknown host {host!r}; expected gtk or gpu")
        if host not in out:
            out.append(host)
    return out


def validate_output_dir(path, live_capture):
    resolved = Path(path).expanduser().resolve()
    if live_capture and (resolved == Path("/tmp") or Path("/tmp") in resolved.parents):
        raise ValueError("Live capture outputs must not be written under /tmp; pass an --out path under /mnt/localssd or a worktree")
    return resolved


def gtk_settings_ini(theme, reduced_motion=True):
    _ = theme
    animations = 0 if reduced_motion else 1
    lines = [
        "[Settings]",
        "gtk-theme-name=Adwaita",
        "gtk-font-name=Adwaita Sans 11",
        "gtk-xft-antialias=1",
        "gtk-xft-hinting=1",
        "gtk-xft-hintstyle=hintslight",
        "gtk-xft-rgba=none",
        "gtk-xft-dpi=98304",
        "gtk-cursor-theme-name=Adwaita",
        "gtk-cursor-theme-size=24",
        "gtk-decoration-layout=appmenu:close",
        "gtk-enable-primary-paste=false",
        f"gtk-enable-animations={animations}",
    ]
    return "\n".join(lines) + "\n"


def fontconfig_xml():
    return """<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <alias>
    <family>sans-serif</family>
    <prefer><family>Adwaita Sans</family></prefer>
  </alias>
  <match target="font">
    <edit name="antialias" mode="assign"><bool>true</bool></edit>
    <edit name="hinting" mode="assign"><bool>true</bool></edit>
    <edit name="hintstyle" mode="assign"><const>hintslight</const></edit>
    <edit name="rgba" mode="assign"><const>none</const></edit>
  </match>
</fontconfig>
"""


def prepare_session_files(session_dir, theme, reduced_motion=True):
    session_dir = Path(session_dir)
    for subdir in ("config/gtk-4.0", "cache", "state", "data", "tmp", "nvidia", "fontconfig"):
        (session_dir / subdir).mkdir(parents=True, exist_ok=True)
    ini_path = session_dir / "config" / "gtk-4.0" / "settings.ini"
    ini_path.write_text(gtk_settings_ini(theme, reduced_motion=reduced_motion))
    fc_path = session_dir / "fontconfig" / "fonts.conf"
    fc_path.write_text(fontconfig_xml())
    return ini_path, fc_path


def build_isolated_env(
    host,
    theme,
    width,
    height,
    scale,
    states,
    fixture,
    capture_dir,
    session_dir,
    executable,
    a11y_helper=A11Y_HELPER,
    base_env=None,
    timeout_ms=600000,
    run_id=None,
    reduced_motion=True,
):
    source_env = os.environ if base_env is None else base_env
    env = {
        k: v
        for k, v in source_env.items()
        if k not in STRIPPED_ENV_EXACT and not k.startswith(STRIPPED_ENV_PREFIXES)
    }
    session_dir = Path(session_dir)
    capture_dir = Path(capture_dir)
    state_names = [s.name if isinstance(s, StateSpec) else str(s) for s in states]
    env.update(
        {
            "TMPDIR": str(session_dir / "tmp"),
            "XDG_CONFIG_HOME": str(session_dir / "config"),
            "XDG_CACHE_HOME": str(session_dir / "cache"),
            "XDG_STATE_HOME": str(session_dir / "state"),
            "XDG_DATA_HOME": str(session_dir / "data"),
            "__GL_SHADER_DISK_CACHE_PATH": str(session_dir / "nvidia"),
            "FONTCONFIG_FILE": str(session_dir / "fontconfig" / "fonts.conf"),
            "GVFS_DISABLE_FUSE": "1",
            "GTK_A11Y": "atspi",
            "RUST_BACKTRACE": "1",
            "LAYER_MOTION_VIEWPORT": f"{width * scale}x{height * scale}",
            "LAYER_MOTION_SCALE": str(scale),
            "LAYER_MOTION_REFRESH": "120",
            "LAYER_NATIVE_EVENT_MS": "16",
            "LAYER_NATIVE_INPUT_TRACE": "1",
            "LAYER_NATIVE_TEST_TIMEOUT_MS": str(timeout_ms),
            "LAYER_NATIVE_TEST_EXECUTABLE": str(executable),
            "LAYER_NATIVE_CAPTURE_DIR": str(capture_dir),
            "LAYER_PACING_GPU_TIMESTAMPS": "0",
            "CAPY_NATIVE_TEST_THEME": theme,
            "CAPY_PARITY_HOST": host,
            "CAPY_PARITY_THEME": theme,
            "CAPY_PARITY_SIZE": f"{width}x{height}",
            "CAPY_PARITY_SCALE": str(scale),
            "CAPY_PARITY_STATES": ",".join(state_names),
            "CAPY_PARITY_JOURNEYS": journey_environment(state_names),
            "CAPY_PARITY_FIXTURE": str(fixture) if fixture else "none",
            "CAPY_PARITY_A11Y_HELPER": str(a11y_helper),
            "CAPY_PARITY_REDUCED_MOTION": "1" if reduced_motion else "0",
        }
    )
    if run_id is not None:
        env["CAPY_PARITY_RUN_ID"] = str(run_id)
    return env


def extract_cargo_test_executable(stdout_jsonl, target_name="parity_capture"):
    found = set()
    for line in stdout_jsonl.splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if (
            item.get("reason") == "compiler-artifact"
            and item.get("profile", {}).get("test")
            and item.get("target", {}).get("name") == target_name
            and item.get("executable")
        ):
            found.add(item["executable"])
    if len(found) != 1:
        raise RuntimeError(f"Expected 1 cargo test executable for {target_name}, found {len(found)}")
    return Path(found.pop()).resolve(strict=True)


def build_test_executable(host, root=ROOT, log_path=None):
    package = "layer-linux" if host == "gtk" else "layer-linux-gpu"
    cmd = [
        "cargo",
        "test",
        "--locked",
        "--release",
        "-p",
        package,
        "--test",
        "parity_capture",
        "--no-run",
        "--message-format=json",
    ]
    proc = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
    if log_path is not None:
        Path(log_path).write_text(proc.stdout + proc.stderr)
    if proc.returncode != 0:
        raise RuntimeError(f"Failed building {package} parity_capture:\n{proc.stderr}")
    return extract_cargo_test_executable(proc.stdout, "parity_capture")


def cleanup_private_brokers(session_tmp_dir):
    tmp_bytes = os.fsencode(str(Path(session_tmp_dir).resolve()))
    if len(tmp_bytes) < 12 or tmp_bytes == b"/tmp":
        return []
    uid = os.getuid()
    killed = []
    for proc_dir in Path("/proc").iterdir():
        if not proc_dir.name.isdecimal():
            continue
        try:
            if proc_dir.stat().st_uid != uid:
                continue
            cmdline = (proc_dir / "cmdline").read_bytes().split(b"\0")
            environ = (proc_dir / "environ").read_bytes().split(b"\0")
            if b"TMPDIR=" + tmp_bytes not in environ:
                continue
            if not any(x.startswith(b"XDG_RUNTIME_DIR=" + tmp_bytes + b"/capy-workspace-motion.") for x in environ):
                continue
            exe = Path(os.fsdecode(cmdline[0])).name
            if exe not in ("dbus-broker", "dbus-broker-launch", "dbus-daemon"):
                continue
            if exe in ("dbus-broker-launch", "dbus-daemon") and not any(
                arg == b"--config-file=/usr/share/defaults/at-spi2/accessibility.conf" for arg in cmdline
            ):
                continue
            pid = int(proc_dir.name)
            os.kill(pid, signal.SIGTERM)
            killed.append(pid)
        except (OSError, ValueError, IndexError):
            continue
    return killed


def run_host_capture(
    host,
    theme,
    width,
    height,
    scale,
    states,
    fixture,
    out_dir,
    executable,
    root=ROOT,
    gpu_lock=DEFAULT_GPU_LOCK,
    use_lock=True,
    timeout_ms=600000,
    run_id=None,
    reduced_motion=True,
):
    capture_dir = Path(out_dir) / host / theme
    capture_dir.mkdir(parents=True, exist_ok=True)
    session_dir = Path(out_dir) / "session" / f"{host}-{theme}"
    prepare_session_files(session_dir, theme, reduced_motion=reduced_motion)
    runtime_tmp = session_dir / "tmp"
    ephemeral_tmp = None
    if len(str(runtime_tmp)) > 44 and Path("/mnt/localssd").is_dir():
        ephemeral_tmp = Path(tempfile.mkdtemp(prefix=f"p-{host[0]}{theme[0]}-", dir="/mnt/localssd"))
        runtime_tmp = ephemeral_tmp
    env = build_isolated_env(
        host=host,
        theme=theme,
        width=width,
        height=height,
        scale=scale,
        states=states,
        fixture=fixture,
        capture_dir=capture_dir,
        session_dir=session_dir,
        executable=executable,
        timeout_ms=timeout_ms,
        run_id=run_id,
        reduced_motion=reduced_motion,
    )
    env["TMPDIR"] = str(runtime_tmp)
    platform_arg = "gtk" if host == "gtk" else "gpu-wayland"
    cmd = [
        "bash",
        "tools/performance/workspace-motion.sh",
        platform_arg,
        "--native-test=native_parity_capture",
        "--native-storage",
    ]
    log_path = session_dir / "run.log"
    lock_file = None
    try:
        if use_lock and gpu_lock is not None:
            Path(gpu_lock).parent.mkdir(parents=True, exist_ok=True)
            lock_file = open(gpu_lock, "w")
            fcntl.flock(lock_file.fileno(), fcntl.LOCK_EX)
        with log_path.open("w") as log_handle:
            proc = subprocess.run(cmd, cwd=root, env=env, stdout=log_handle, stderr=subprocess.STDOUT)
    finally:
        cleanup_private_brokers(runtime_tmp)
        if ephemeral_tmp is not None:
            import shutil

            shutil.rmtree(ephemeral_tmp, ignore_errors=True)
        if lock_file is not None:
            fcntl.flock(lock_file.fileno(), fcntl.LOCK_UN)
            lock_file.close()
    if proc.returncode != 0:
        tail = "\n".join(log_path.read_text(errors="replace").splitlines()[-40:])
        raise RuntimeError(f"Capture failed for {host}/{theme} (exit {proc.returncode}):\n{tail}")
    return capture_dir


def srgb_to_lab(rgb):
    def to_linear(channel):
        c = channel / 255.0
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    r, g, b = (to_linear(v) for v in rgb)
    x = (r * 0.4124564 + g * 0.3575761 + b * 0.1804375) / 0.95047
    y = r * 0.2126729 + g * 0.7151522 + b * 0.0721750
    z = (r * 0.0193339 + g * 0.1191920 + b * 0.9503041) / 1.08883

    def f(t):
        return t ** (1.0 / 3.0) if t > 0.008856 else (7.787 * t) + (16.0 / 116.0)

    fx, fy, fz = f(x), f(y), f(z)
    l_val = 116.0 * fy - 16.0
    a_val = 500.0 * (fx - fy)
    b_val = 200.0 * (fy - fz)
    return (round(l_val, 3), round(a_val, 3), round(b_val, 3))


def delta_e_cie76(rgb_a, rgb_b):
    lab_a = srgb_to_lab(rgb_a)
    lab_b = srgb_to_lab(rgb_b)
    return round(math.sqrt(sum((x - y) ** 2 for x, y in zip(lab_a, lab_b))), 3)


def rgb_to_hex(rgb):
    return "#%02X%02X%02X" % (int(rgb[0]), int(rgb[1]), int(rgb[2]))


def sample_point_median(image, x, y, radius=1):
    arr = np.asarray(image.convert("RGB"))
    height, width = arr.shape[:2]
    px = int(round(x))
    py = int(round(y))
    if px < 0 or py < 0 or px >= width or py >= height:
        return None
    patch = arr[max(0, py - radius) : min(height, py + radius + 1), max(0, px - radius) : min(width, px + radius + 1)]
    median_rgb = [int(v) for v in np.median(patch.reshape(-1, 3), axis=0).round()]
    return {
        "xy": [px, py],
        "rgb": median_rgb,
        "hex": rgb_to_hex(median_rgb),
        "lab": list(srgb_to_lab(median_rgb)),
    }


def _crop_array(image, rect, scale=1.0):
    if not valid_bounds(rect):
        return None
    arr = np.asarray(image.convert("RGB"))
    height, width = arr.shape[:2]
    x0 = max(0, int(math.floor(rect[0] * scale)))
    y0 = max(0, int(math.floor(rect[1] * scale)))
    x1 = min(width, int(math.ceil((rect[0] + rect[2]) * scale)))
    y1 = min(height, int(math.ceil((rect[1] + rect[3]) * scale)))
    if x1 <= x0 or y1 <= y0:
        return None
    return arr[y0:y1, x0:x1], (x0, y0)


def sample_interior_mode(image, rect, scale=1.0, inset_x_frac=0.2, inset_y_frac=0.1):
    cropped = _crop_array(image, rect, scale)
    if cropped is None:
        return None
    patch, (x0, y0) = cropped
    h, w = patch.shape[:2]
    ix = int(round(w * inset_x_frac)) if w >= 12 else 0
    iy = int(round(h * inset_y_frac)) if h >= 12 else 0
    if w - 2 * ix < 2:
        ix = 0
    if h - 2 * iy < 2:
        iy = 0
    inner = patch[iy : h - iy, ix : w - ix]
    if inner.size == 0:
        inner = patch
        ix, iy = 0, 0
    flat = inner.reshape(-1, 3)
    vals, counts = np.unique(flat, axis=0, return_counts=True)
    idx = int(np.argmax(counts))
    rgb = [int(v) for v in vals[idx]]
    matches = np.all(inner == vals[idx], axis=2)
    ys, xs = np.nonzero(matches)
    mid = len(ys) // 2
    px = x0 + ix + int(xs[mid])
    py = y0 + iy + int(ys[mid])
    return {
        "xy": [px, py],
        "rgb": rgb,
        "hex": rgb_to_hex(rgb),
        "lab": list(srgb_to_lab(rgb)),
        "coverage_pct": round(100.0 * float(counts[idx]) / float(len(flat)), 2),
    }


def sample_extreme_ink(image, rect, scale, theme):
    cropped = _crop_array(image, rect, scale)
    if cropped is None:
        return None
    patch, (x0, y0) = cropped
    luma = 0.2126 * patch[:, :, 0] + 0.7152 * patch[:, :, 1] + 0.0722 * patch[:, :, 2]
    flat_idx = int(np.argmax(luma) if theme == "dark" else np.argmin(luma))
    ry, rx = divmod(flat_idx, patch.shape[1])
    rgb = [int(v) for v in patch[ry, rx]]
    return {
        "xy": [x0 + rx, y0 + ry],
        "rgb": rgb,
        "hex": rgb_to_hex(rgb),
        "lab": list(srgb_to_lab(rgb)),
    }


def sample_accent_pixel(image, rect, scale):
    cropped = _crop_array(image, rect, scale)
    if cropped is None:
        return None
    patch, (x0, y0) = cropped
    chroma = np.max(patch, axis=2).astype(np.int16) - np.min(patch, axis=2).astype(np.int16)
    max_chroma = int(np.max(chroma))
    if max_chroma < 18:
        return None
    flat_idx = int(np.argmax(chroma))
    ry, rx = divmod(flat_idx, patch.shape[1])
    rgb = [int(v) for v in patch[ry, rx]]
    return {
        "xy": [x0 + rx, y0 + ry],
        "rgb": rgb,
        "hex": rgb_to_hex(rgb),
        "lab": list(srgb_to_lab(rgb)),
        "chroma": max_chroma,
    }


def compare_color_samples(gtk_sample, gpu_sample):
    if gtk_sample is None or gpu_sample is None:
        return {
            "gtk": gtk_sample,
            "gpu": gpu_sample,
            "delta_rgb": None,
            "max_channel_delta": None,
            "exact_match": None,
            "delta_e": None,
        }
    g_rgb = gtk_sample["rgb"]
    b_rgb = gpu_sample["rgb"]
    delta_rgb = [b_rgb[0] - g_rgb[0], b_rgb[1] - g_rgb[1], b_rgb[2] - g_rgb[2]]
    max_channel_delta = max(abs(d) for d in delta_rgb)
    return {
        "gtk": gtk_sample,
        "gpu": gpu_sample,
        "delta_rgb": delta_rgb,
        "max_channel_delta": max_channel_delta,
        "exact_match": max_channel_delta == 0,
        "delta_e": delta_e_cie76(g_rgb, b_rgb),
    }


def compute_shift_delta(default_sample, active_sample):
    if default_sample is None or active_sample is None:
        return None
    d_rgb = default_sample["rgb"]
    a_rgb = active_sample["rgb"]
    return {
        "from_rgb": d_rgb,
        "to_rgb": a_rgb,
        "delta_rgb": [a_rgb[0] - d_rgb[0], a_rgb[1] - d_rgb[1], a_rgb[2] - d_rgb[2]],
        "delta_e": delta_e_cie76(d_rgb, a_rgb),
    }


def normalize_cursor(value):
    if not isinstance(value, str):
        return "unavailable"
    cleaned = value.strip().lower()
    if cleaned in CURSOR_ALIASES:
        cleaned = CURSOR_ALIASES[cleaned]
    if cleaned in KNOWN_CURSOR_NAMES:
        return cleaned
    return "unavailable"


def extract_cursor(meta=None, inventory=None):
    if isinstance(meta, dict):
        direct = normalize_cursor(meta.get("cursor"))
        if direct != "unavailable":
            return direct
    if isinstance(inventory, dict):
        direct = normalize_cursor(inventory.get("cursor"))
        if direct != "unavailable":
            return direct
        for entry in inventory.get("picked_ancestry") or []:
            if isinstance(entry, dict):
                candidate = normalize_cursor(entry.get("cursor"))
                if candidate != "unavailable":
                    return candidate
    return "unavailable"


def compare_cursors(gtk_cursor, gpu_cursor, expected_cursor=None):
    g = normalize_cursor(gtk_cursor)
    b = normalize_cursor(gpu_cursor)
    exp = normalize_cursor(expected_cursor) if expected_cursor is not None else None
    if exp == "unavailable":
        exp = None
    gtk_available = g != "unavailable"
    gpu_available = b != "unavailable"
    gtk_matches_expected = (g == exp) if (exp is not None and gtk_available) else None
    gpu_matches_expected = (b == exp) if (exp is not None and gpu_available) else None
    hosts_match = (g == b) if (gtk_available and gpu_available) else None
    if not (gtk_available and gpu_available):
        matched = None
        status = "unavailable"
    elif exp is not None:
        matched = g == exp and b == exp
        status = "matched" if matched else "mismatch"
    else:
        matched = g == b
        status = "matched" if matched else "mismatch"
    return {
        "expected": exp,
        "gtk": g,
        "gpu": b,
        "gtk_matches_expected": gtk_matches_expected,
        "gpu_matches_expected": gpu_matches_expected,
        "hosts_match": hosts_match,
        "matched": matched,
        "status": status,
    }


def _canonical_control_key(node):
    nid = (node.get("id") or "").strip().casefold()
    if nid in ID_TO_SEMANTIC_KEY:
        return ID_TO_SEMANTIC_KEY[nid], "id"
    name = (node.get("name") or "").strip().casefold()
    role = normalize_role(node.get("role"))
    raw_key = (name, role)
    if raw_key in SEMANTIC_CONTROL_ALIASES:
        return SEMANTIC_CONTROL_ALIASES[raw_key], "alias"
    return raw_key, "exact"


def extract_actionable_nodes(a11y_doc):
    if not a11y_completeness(a11y_doc)["available"]:
        return []
    nodes = a11y_doc.get("nodes") or []
    out = []
    seen = set()
    for node in nodes:
        bounds = node.get("window_bounds")
        if not valid_bounds(bounds):
            continue
        states = set(node.get("states") or [])
        if states and not ("visible" in states and "showing" in states):
            continue
        role = normalize_role(node.get("role"))
        if role in NON_ACTIONABLE_ROLES:
            continue
        name = (node.get("name") or "").strip()
        nid = (node.get("id") or "").strip()
        if not name and not nid:
            continue
        norm_bounds = [round(float(v), 2) for v in bounds]
        dedup_key = (name.casefold(), role, tuple(norm_bounds))
        if dedup_key in seen:
            continue
        seen.add(dedup_key)
        canonical_key, key_source = _canonical_control_key(node)
        out.append(
            {
                "name": name,
                "role": role,
                "raw_role": node.get("role") or "",
                "id": nid,
                "bounds": norm_bounds,
                "states": sorted(states),
                "actions": list(node.get("actions") or []),
                "canonical_key": canonical_key,
                "key_source": key_source,
            }
        )
    return out


def _rect_delta(gtk_rect, gpu_rect):
    dx = round(gpu_rect[0] - gtk_rect[0], 2)
    dy = round(gpu_rect[1] - gtk_rect[1], 2)
    dw = round(gpu_rect[2] - gtk_rect[2], 2)
    dh = round(gpu_rect[3] - gtk_rect[3], 2)
    return {
        "dx": dx,
        "dy": dy,
        "dw": dw,
        "dh": dh,
        "max_abs": round(max(abs(dx), abs(dy), abs(dw), abs(dh)), 2),
    }


def _in_rect(bounds, container):
    if not valid_bounds(bounds) or not valid_bounds(container):
        return False
    return rect_contains_point(container, center_of(bounds))


def match_a11y_nodes(gtk_a11y, gpu_a11y, gtk_panel_rect=None, gpu_panel_rect=None, gtk_viewport=None, gpu_viewport=None):
    gtk_info = a11y_completeness(gtk_a11y)
    gpu_info = a11y_completeness(gpu_a11y)
    gtk_available = gtk_info["available"]
    gpu_available = gpu_info["available"]
    gtk_truncated = gtk_info["truncated"]
    gpu_truncated = gpu_info["truncated"]
    truncated = gtk_truncated or gpu_truncated
    available = gtk_available and gpu_available

    def viewport_nodes(doc, is_available, viewport):
        if not is_available:
            return None, None
        all_nodes = extract_actionable_nodes(doc)
        if viewport is None:
            return all_nodes, None
        on_screen = [node for node in all_nodes if _rects_overlap(node["bounds"], viewport)]
        return on_screen, len(all_nodes) - len(on_screen)

    gtk_nodes, gtk_offscreen = viewport_nodes(gtk_a11y, gtk_available, gtk_viewport)
    gpu_nodes, gpu_offscreen = viewport_nodes(gpu_a11y, gpu_available, gpu_viewport)
    if not available:
        return {
            "status": "unavailable",
            "available": False,
            "complete": False,
            "truncated": truncated,
            "gtk_available": gtk_available,
            "gpu_available": gpu_available,
            "gtk_truncated": gtk_truncated,
            "gpu_truncated": gpu_truncated,
            "gtk_reason": gtk_info["reason"],
            "gpu_reason": gpu_info["reason"],
            "gtk_actionable_count": len(gtk_nodes) if gtk_nodes is not None else None,
            "gpu_actionable_count": len(gpu_nodes) if gpu_nodes is not None else None,
            "gtk_offscreen_actionable_count": gtk_offscreen,
            "gpu_offscreen_actionable_count": gpu_offscreen,
            "matched_count": None,
            "missing_on_gpu_count": None,
            "extra_on_gpu_count": None,
            "ambiguous_count": None,
            "ambiguous_missing_on_gpu_count": None,
            "ambiguous_extra_on_gpu_count": None,
            "multiplicity_mismatch_count": None,
            "total_missing_on_gpu_count": None,
            "total_extra_on_gpu_count": None,
            "max_abs_delta": None,
            "layers_scope": {
                "matched_count": None,
                "missing_on_gpu_count": None,
                "extra_on_gpu_count": None,
                "ambiguous_count": None,
                "ambiguous_missing_on_gpu_count": None,
                "ambiguous_extra_on_gpu_count": None,
                "multiplicity_mismatch_count": None,
                "max_abs_delta": None,
            },
            "matched": [],
            "missing_on_gpu": [],
            "extra_on_gpu": [],
            "ambiguous": [],
        }

    gtk_by_key = collections.defaultdict(list)
    gpu_by_key = collections.defaultdict(list)
    for node in gtk_nodes:
        gtk_by_key[node["canonical_key"]].append(node)
    for node in gpu_nodes:
        gpu_by_key[node["canonical_key"]].append(node)

    matched = []
    missing_on_gpu = []
    extra_on_gpu = []
    ambiguous = []

    for key in sorted(set(gtk_by_key) | set(gpu_by_key)):
        g_list = gtk_by_key.get(key, [])
        b_list = gpu_by_key.get(key, [])
        if not b_list:
            for node in g_list:
                missing_on_gpu.append(
                    {
                        "name": node["name"],
                        "role": node["role"],
                        "id": node["id"],
                        "gtk_bounds": node["bounds"],
                        "in_layers": _in_rect(node["bounds"], gtk_panel_rect),
                    }
                )
            continue
        if not g_list:
            for node in b_list:
                extra_on_gpu.append(
                    {
                        "name": node["name"],
                        "role": node["role"],
                        "id": node["id"],
                        "gpu_bounds": node["bounds"],
                        "in_layers": _in_rect(node["bounds"], gpu_panel_rect),
                    }
                )
            continue

        if len(g_list) == 1 and len(b_list) == 1:
            g_node, b_node = g_list[0], b_list[0]
            match_kind = "exact" if (g_node["key_source"] == "exact" and b_node["key_source"] == "exact") else "alias"
            if g_node["key_source"] == "id" or b_node["key_source"] == "id":
                match_kind = "id"
            matched.append(
                {
                    "name": g_node["name"] or b_node["name"],
                    "gpu_name": b_node["name"],
                    "role": key[1],
                    "match_kind": match_kind,
                    "gtk_id": g_node["id"],
                    "gpu_id": b_node["id"],
                    "gtk_bounds": g_node["bounds"],
                    "gpu_bounds": b_node["bounds"],
                    "delta": _rect_delta(g_node["bounds"], b_node["bounds"]),
                    "gtk_states": g_node["states"],
                    "gpu_states": b_node["states"],
                    "gtk_actions": g_node["actions"],
                    "gpu_actions": b_node["actions"],
                    "in_layers": _in_rect(g_node["bounds"], gtk_panel_rect) or _in_rect(b_node["bounds"], gpu_panel_rect),
                }
            )
        elif len(g_list) == len(b_list):
            g_sorted = sorted(g_list, key=lambda n: (n["bounds"][1], n["bounds"][0]))
            b_sorted = sorted(b_list, key=lambda n: (n["bounds"][1], n["bounds"][0]))
            for idx, (g_node, b_node) in enumerate(zip(g_sorted, b_sorted)):
                matched.append(
                    {
                        "name": g_node["name"] or b_node["name"],
                        "gpu_name": b_node["name"],
                        "role": key[1],
                        "match_kind": f"ordered-{idx}",
                        "gtk_id": g_node["id"],
                        "gpu_id": b_node["id"],
                        "gtk_bounds": g_node["bounds"],
                        "gpu_bounds": b_node["bounds"],
                        "delta": _rect_delta(g_node["bounds"], b_node["bounds"]),
                        "gtk_states": g_node["states"],
                        "gpu_states": b_node["states"],
                        "gtk_actions": g_node["actions"],
                        "gpu_actions": b_node["actions"],
                        "in_layers": _in_rect(g_node["bounds"], gtk_panel_rect) or _in_rect(b_node["bounds"], gpu_panel_rect),
                    }
                )
        else:
            in_layers = any(_in_rect(n["bounds"], gtk_panel_rect) for n in g_list) or any(
                _in_rect(n["bounds"], gpu_panel_rect) for n in b_list
            )
            count_delta = len(b_list) - len(g_list)
            ambiguous.append(
                {
                    "key": list(key),
                    "name": g_list[0]["name"] or b_list[0]["name"],
                    "role": key[1],
                    "gtk_count": len(g_list),
                    "gpu_count": len(b_list),
                    "count_delta": count_delta,
                    "multiplicity": f"{len(g_list)} vs {len(b_list)}",
                    "missing_count": max(0, len(g_list) - len(b_list)),
                    "extra_count": max(0, len(b_list) - len(g_list)),
                    "in_layers": in_layers,
                    "gtk_bounds": [n["bounds"] for n in g_list],
                    "gpu_bounds": [n["bounds"] for n in b_list],
                }
            )

    matched.sort(key=lambda row: (-row["delta"]["max_abs"], row["name"].casefold()))
    max_delta = max((row["delta"]["max_abs"] for row in matched), default=None)
    layers_matched = [row for row in matched if row["in_layers"]]
    layers_missing = [row for row in missing_on_gpu if row["in_layers"]]
    layers_extra = [row for row in extra_on_gpu if row["in_layers"]]
    layers_ambiguous = [row for row in ambiguous if row["in_layers"]]
    ambiguous_missing = sum(row["missing_count"] for row in ambiguous)
    ambiguous_extra = sum(row["extra_count"] for row in ambiguous)
    multiplicity_mismatch = sum(abs(row["count_delta"]) for row in ambiguous)
    layers_ambiguous_missing = sum(row["missing_count"] for row in layers_ambiguous)
    layers_ambiguous_extra = sum(row["extra_count"] for row in layers_ambiguous)
    layers_multiplicity_mismatch = sum(abs(row["count_delta"]) for row in layers_ambiguous)

    return {
        "status": "truncated" if truncated else "ok",
        "available": True,
        "complete": not truncated,
        "truncated": truncated,
        "gtk_available": True,
        "gpu_available": True,
        "gtk_truncated": gtk_truncated,
        "gpu_truncated": gpu_truncated,
        "gtk_reason": gtk_info["reason"],
        "gpu_reason": gpu_info["reason"],
        "gtk_actionable_count": len(gtk_nodes),
        "gpu_actionable_count": len(gpu_nodes),
        "gtk_offscreen_actionable_count": gtk_offscreen,
        "gpu_offscreen_actionable_count": gpu_offscreen,
        "matched_count": len(matched),
        "missing_on_gpu_count": len(missing_on_gpu),
        "extra_on_gpu_count": len(extra_on_gpu),
        "ambiguous_count": len(ambiguous),
        "ambiguous_missing_on_gpu_count": ambiguous_missing,
        "ambiguous_extra_on_gpu_count": ambiguous_extra,
        "multiplicity_mismatch_count": multiplicity_mismatch,
        "total_missing_on_gpu_count": len(missing_on_gpu) + ambiguous_missing,
        "total_extra_on_gpu_count": len(extra_on_gpu) + ambiguous_extra,
        "max_abs_delta": max_delta,
        "layers_scope": {
            "matched_count": len(layers_matched),
            "missing_on_gpu_count": len(layers_missing),
            "extra_on_gpu_count": len(layers_extra),
            "ambiguous_count": len(layers_ambiguous),
            "ambiguous_missing_on_gpu_count": layers_ambiguous_missing,
            "ambiguous_extra_on_gpu_count": layers_ambiguous_extra,
            "multiplicity_mismatch_count": layers_multiplicity_mismatch,
            "max_abs_delta": max((row["delta"]["max_abs"] for row in layers_matched), default=None),
        },
        "matched": matched,
        "missing_on_gpu": missing_on_gpu,
        "extra_on_gpu": extra_on_gpu,
        "ambiguous": ambiguous,
    }


def _is_number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _rects_overlap(a, b):
    if not valid_bounds(a) or not valid_bounds(b):
        return False
    return not (
        a[0] + a[2] <= b[0]
        or b[0] + b[2] <= a[0]
        or a[1] + a[3] <= b[1]
        or b[1] + b[3] <= a[1]
    )


def measure_raster_text_ink(image, rect, scale=1.0, theme=None):
    _ = theme
    cropped = _crop_array(image, rect, scale)
    if cropped is None:
        return None
    patch, (x0, y0) = cropped
    h, w = patch.shape[:2]
    if h >= 3 and w >= 3:
        border = np.concatenate(
            [
                patch[0, :, :],
                patch[-1, :, :],
                patch[1:-1, 0, :],
                patch[1:-1, -1, :],
            ],
            axis=0,
        )
    else:
        border = patch.reshape(-1, 3)
    vals, counts = np.unique(border, axis=0, return_counts=True)
    bg_rgb = vals[int(np.argmax(counts))].astype(np.int16)
    dist = np.max(np.abs(patch.astype(np.int16) - bg_rgb), axis=2)
    ink_mask = dist >= 16
    if not np.any(ink_mask):
        return None
    if np.any(ink_mask[0]) or np.any(ink_mask[-1]) or np.any(ink_mask[:, 0]) or np.any(ink_mask[:, -1]):
        return None
    interior = patch.reshape(-1, 3)
    if np.count_nonzero(np.all(interior == bg_rgb, axis=1)) < len(interior) / 2:
        return None
    ys, xs = np.nonzero(ink_mask)
    sc = float(scale) if scale and scale > 0 else 1.0
    ink_x0 = (x0 + int(xs.min())) / sc
    ink_y0 = (y0 + int(ys.min())) / sc
    ink_x1 = (x0 + int(xs.max()) + 1) / sc
    ink_y1 = (y0 + int(ys.max()) + 1) / sc
    row_counts = np.sum(ink_mask, axis=1)
    max_row = int(np.max(row_counts))
    dense_rows = np.nonzero(row_counts >= max(1, int(math.ceil(max_row * 0.25))))[0]
    baseline_row = int(dense_rows[-1]) if len(dense_rows) else int(ys.max())
    return {
        "ink_bounds": [
            round(ink_x0, 2),
            round(ink_y0, 2),
            round(ink_x1 - ink_x0, 2),
            round(ink_y1 - ink_y0, 2),
        ],
        "baseline_kind": "raster_ink_bottom_proxy",
        "baseline_y": round((y0 + baseline_row + 1) / sc, 2),
        "ink_pixels": int(np.count_nonzero(ink_mask)),
    }


def extract_text_entries(a11y_doc, inventory_doc=None, image=None, scale=1.0, theme=None):
    entries = collections.defaultdict(list)
    order_index = 0
    for node in (a11y_doc or {}).get("nodes") or []:
        outer_raw = node.get("window_bounds")
        text_raw = node.get("text_bounds")
        outer_bounds = [round(float(v), 2) for v in outer_raw] if valid_bounds(outer_raw) else None
        layout_bounds = [round(float(v), 2) for v in text_raw] if valid_bounds(text_raw) else None
        bounds = layout_bounds if layout_bounds is not None else outer_bounds
        if bounds is None:
            continue
        states = set(node.get("states") or [])
        if states and not ("visible" in states and "showing" in states):
            continue
        role = normalize_role(node.get("role"))
        if role not in ("label", "text", "tab", "menuitem", "button"):
            continue
        text = (node.get("text") or node.get("name") or "").strip()
        if not text:
            continue
        source = "a11y_text_bounds" if layout_bounds is not None else "a11y_window_bounds"
        extents_kind = "text_layout" if layout_bounds is not None else "outer_widget_only"
        explicit_ink = [round(float(v), 2) for v in node["ink_bounds"]] if valid_bounds(node.get("ink_bounds")) else None
        explicit_baseline = round(float(node["baseline_y"]), 2) if _is_number(node.get("baseline_y")) else None
        path = list(node.get("path") or [])
        nid = (node.get("id") or "").strip()
        if any(
            existing["bounds"] == bounds and existing["outer_bounds"] == outer_bounds
            for existing in entries[text]
        ):
            continue
        entries[text].append(
            {
                "text": text,
                "id": nid,
                "path": path,
                "order_index": order_index,
                "bounds": bounds,
                "outer_bounds": outer_bounds,
                "layout_bounds": layout_bounds,
                "ink_bounds": explicit_ink,
                "baseline_y": explicit_baseline,
                "has_text_extents": layout_bounds is not None or explicit_ink is not None,
                "extents_kind": extents_kind,
                "source": source,
                "role": role,
            }
        )
        order_index += 1

    def merge_inventory_entry(text, norm_bounds, source, extra):
        nonlocal order_index
        for existing in entries[text]:
            ref = existing["outer_bounds"] or existing["bounds"]
            if _rects_overlap(ref, norm_bounds) or _center_distance(ref, norm_bounds) <= 12.0:
                existing["layout_bounds"] = norm_bounds
                existing["bounds"] = norm_bounds
                existing["source"] = source
                existing["has_text_extents"] = True
                existing["extents_kind"] = "text_layout"
                for k, v in extra.items():
                    if v is not None:
                        existing[k] = v
                return
        item = {
            "text": text,
            "id": extra.get("id") or "",
            "path": [],
            "order_index": order_index,
            "bounds": norm_bounds,
            "outer_bounds": extra.get("outer_bounds") or norm_bounds,
            "layout_bounds": norm_bounds,
            "ink_bounds": extra.get("ink_bounds"),
            "baseline_y": extra.get("baseline_y"),
            "has_text_extents": True,
            "extents_kind": "text_layout",
            "source": source,
            "role": "label",
        }
        for k, v in extra.items():
            if k not in item and v is not None:
                item[k] = v
        entries[text].append(item)
        order_index += 1

    if isinstance(inventory_doc, dict):
        for widget in inventory_doc.get("widgets") or []:
            if not isinstance(widget, dict) or widget.get("type") != "GtkLabel":
                continue
            text = (widget.get("text") or "").strip()
            bounds = widget.get("bounds")
            if not text or not valid_bounds(bounds):
                continue
            norm = [round(float(v), 2) for v in bounds]
            layout = widget.get("label_layout")
            extra = {
                "id": (widget.get("id") or "").strip(),
                "layout_px": list(layout) if isinstance(layout, (list, tuple)) and len(layout) == 2 else None,
                "font": widget.get("font"),
                "ink_bounds": (
                    [round(float(v), 2) for v in widget["ink_bounds"]]
                    if valid_bounds(widget.get("ink_bounds"))
                    else None
                ),
                "baseline_y": round(float(widget["baseline_y"]), 2) if _is_number(widget.get("baseline_y")) else None,
            }
            merge_inventory_entry(text, norm, "gtk_label_inventory", extra)
        panels = inventory_doc.get("panels")
        if isinstance(panels, dict):
            for panel_name, panel in panels.items():
                if not isinstance(panel, dict):
                    continue
                for elem in panel.get("elements") or []:
                    if not isinstance(elem, dict) or elem.get("kind") != "text_run":
                        continue
                    text = (elem.get("text") or "").strip()
                    bounds = elem.get("rect")
                    if not text or not valid_bounds(bounds):
                        continue
                    norm = [round(float(v), 2) for v in bounds]
                    extra = {
                        "id": (elem.get("id") or "").strip(),
                        "panel": panel_name,
                        "ink_bounds": (
                            [round(float(v), 2) for v in elem["ink_bounds"]]
                            if valid_bounds(elem.get("ink_bounds"))
                            else None
                        ),
                        "baseline_y": round(float(elem["baseline_y"]), 2) if _is_number(elem.get("baseline_y")) else None,
                    }
                    merge_inventory_entry(text, norm, "gpu_text_run", extra)

    if image is not None:
        for group in entries.values():
            for item in group:
                probe_rect = item["layout_bounds"] or item["outer_bounds"] or item["bounds"]
                measured = measure_raster_text_ink(image, probe_rect, scale=scale, theme=theme)
                if measured is None:
                    continue
                item["raster_ink_bounds"] = measured["ink_bounds"]
                item["raster_baseline_y"] = measured["baseline_y"]
                if item["ink_bounds"] is None:
                    item["ink_bounds"] = measured["ink_bounds"]
                if item["baseline_y"] is None:
                    item["baseline_y"] = measured["baseline_y"]
                    item["baseline_kind"] = measured["baseline_kind"]
                if not item["has_text_extents"]:
                    item["has_text_extents"] = True
                    item["extents_kind"] = "raster_ink"
    return entries


def _center_distance(a, b):
    ca = center_of(a)
    cb = center_of(b)
    return math.hypot(ca[0] - cb[0], ca[1] - cb[1])


def _text_order_key(item):
    path = tuple(item.get("path") or ())
    return (0 if path else 1, path, item.get("order_index", 0))


def _pair_scope_text_occurrences(g_scope, b_scope):
    pairs = []
    g_used = set()
    b_used = set()
    b_by_id = collections.defaultdict(list)
    for b_idx, b_item in enumerate(b_scope):
        bid = b_item.get("id") or ""
        if bid:
            b_by_id[bid].append(b_idx)
    for g_idx, g_item in enumerate(g_scope):
        gid = g_item.get("id") or ""
        if gid and b_by_id.get(gid):
            b_idx = b_by_id[gid].pop(0)
            g_used.add(g_idx)
            b_used.add(b_idx)
            pairs.append((g_item, b_item, "id"))
    g_rem = [g_scope[i] for i in range(len(g_scope)) if i not in g_used]
    b_rem = [b_scope[i] for i in range(len(b_scope)) if i not in b_used]
    g_rem.sort(key=_text_order_key)
    b_rem.sort(key=_text_order_key)
    for g_item, b_item in zip(g_rem, b_rem):
        pairs.append((g_item, b_item, "order"))
    return pairs


def match_text_extents(
    gtk_a11y,
    gpu_a11y,
    gtk_inv=None,
    gpu_inv=None,
    gtk_panel_rect=None,
    gpu_panel_rect=None,
    gtk_img=None,
    gpu_img=None,
    scale=1.0,
    theme=None,
):
    gtk_entries = extract_text_entries(gtk_a11y, gtk_inv, image=gtk_img, scale=scale, theme=theme)
    gpu_entries = extract_text_entries(gpu_a11y, gpu_inv, image=gpu_img, scale=scale, theme=theme)
    matched = []
    for text in sorted(set(gtk_entries) & set(gpu_entries)):
        g_all = gtk_entries[text]
        b_all = gpu_entries[text]
        scopes = [
            (
                True,
                [item for item in g_all if _in_rect(item["bounds"], gtk_panel_rect)],
                [item for item in b_all if _in_rect(item["bounds"], gpu_panel_rect)],
            ),
            (
                False,
                [item for item in g_all if not _in_rect(item["bounds"], gtk_panel_rect)],
                [item for item in b_all if not _in_rect(item["bounds"], gpu_panel_rect)],
            ),
        ]
        for both_in_layers, g_scope, b_scope in scopes:
            if not g_scope or not b_scope:
                continue
            scoped_pairs = _pair_scope_text_occurrences(g_scope, b_scope)
            position_swapped = False
            if len(scoped_pairs) >= 2:
                g_visual = sorted(
                    range(len(scoped_pairs)),
                    key=lambda idx: (scoped_pairs[idx][0]["bounds"][1], scoped_pairs[idx][0]["bounds"][0]),
                )
                b_visual = sorted(
                    range(len(scoped_pairs)),
                    key=lambda idx: (scoped_pairs[idx][1]["bounds"][1], scoped_pairs[idx][1]["bounds"][0]),
                )
                position_swapped = g_visual != b_visual
            for occ_idx, (g_item, b_item, match_kind) in enumerate(scoped_pairs):
                bounds_delta = _rect_delta(g_item["bounds"], b_item["bounds"])
                outer_delta = (
                    _rect_delta(g_item["outer_bounds"], b_item["outer_bounds"])
                    if g_item.get("outer_bounds") and b_item.get("outer_bounds")
                    else None
                )
                ink_delta = (
                    _rect_delta(g_item["ink_bounds"], b_item["ink_bounds"])
                    if g_item.get("ink_bounds") and b_item.get("ink_bounds")
                    else None
                )
                g_kind, b_kind = (item.get("baseline_kind", "reported") if item["baseline_y"] is not None else None for item in (g_item, b_item))
                baseline_dy = (
                    round(b_item["baseline_y"] - g_item["baseline_y"], 2)
                    if g_kind is not None and g_kind == b_kind
                    else None
                )
                matched.append(
                    {
                        "text": text,
                        "occurrence_index": occ_idx,
                        "occurrence_count_gtk": len(g_scope),
                        "occurrence_count_gpu": len(b_scope),
                        "match_kind": match_kind,
                        "gtk_id": g_item.get("id") or "",
                        "gpu_id": b_item.get("id") or "",
                        "gtk_bounds": g_item["bounds"],
                        "gpu_bounds": b_item["bounds"],
                        "gtk_outer_bounds": g_item.get("outer_bounds"),
                        "gpu_outer_bounds": b_item.get("outer_bounds"),
                        "gtk_layout_bounds": g_item.get("layout_bounds"),
                        "gpu_layout_bounds": b_item.get("layout_bounds"),
                        "gtk_ink_bounds": g_item.get("ink_bounds"),
                        "gpu_ink_bounds": b_item.get("ink_bounds"),
                        "gtk_baseline_y": g_item.get("baseline_y"),
                        "gpu_baseline_y": b_item.get("baseline_y"),
                        "gtk_source": g_item["source"],
                        "gpu_source": b_item["source"],
                        "gtk_extents_kind": g_item["extents_kind"],
                        "gpu_extents_kind": b_item["extents_kind"],
                        "has_text_extents": bool(g_item["has_text_extents"] and b_item["has_text_extents"]),
                        "gtk_layout_px": g_item.get("layout_px"),
                        "gtk_font": g_item.get("font"),
                        "delta": bounds_delta,
                        "outer_delta": outer_delta,
                        "ink_delta": ink_delta,
                        "baseline_dy": baseline_dy,
                        "gtk_baseline_kind": g_kind,
                        "gpu_baseline_kind": b_kind,
                        "position_swapped": position_swapped,
                        "in_layers": both_in_layers,
                    }
                )
    matched.sort(
        key=lambda row: (
            not row["in_layers"],
            -max(
                row["delta"]["max_abs"],
                abs(row["baseline_dy"]) if row["baseline_dy"] is not None else 0.0,
                row["ink_delta"]["max_abs"] if row["ink_delta"] is not None else 0.0,
            ),
            row["text"],
            row["occurrence_index"],
        )
    )
    return matched


def find_panel_bounds(panel_name, a11y_doc=None, inventory_doc=None, meta=None):
    if isinstance(meta, dict):
        panels = meta.get("panels")
        if isinstance(panels, dict) and valid_bounds(panels.get(panel_name)):
            return [round(float(v), 2) for v in panels[panel_name]]
    if isinstance(inventory_doc, dict):
        panels = inventory_doc.get("panels")
        if isinstance(panels, dict):
            entry = panels.get(panel_name)
            if isinstance(entry, dict) and valid_bounds(entry.get("rect")):
                return [round(float(v), 2) for v in entry["rect"]]
        elif isinstance(panels, list):
            for entry in panels:
                if isinstance(entry, dict) and entry.get("active") == panel_name and valid_bounds(entry.get("bounds")):
                    return [round(float(v), 2) for v in entry["bounds"]]
    if panel_name.casefold() == "layers" and isinstance(a11y_doc, dict):
        found = select_node(a11y_doc.get("nodes") or [], "layers-panel")
        if found.get("found") and valid_bounds(found.get("bounds")):
            return [round(float(v), 2) for v in found["bounds"]]
    return None


def find_opener_bounds(state_spec, a11y_doc=None, meta=None):
    if isinstance(meta, dict) and valid_bounds(meta.get("opener_rect")):
        return [round(float(v), 2) for v in meta["opener_rect"]]
    nodes = (a11y_doc or {}).get("nodes") or []
    if state_spec.target_query:
        found = select_node(nodes, state_spec.target_query)
        if found.get("found") and valid_bounds(found.get("bounds")):
            return [round(float(v), 2) for v in found["bounds"]]
    return None


def find_popup_bounds(state_spec, a11y_doc=None, meta=None):
    if isinstance(meta, dict) and meta.get("host") == "gtk" and meta.get("popup_rect_source") != "gtk_gdk_popup_content":
        return None
    if isinstance(meta, dict) and valid_bounds(meta.get("popup_rect")):
        return [round(float(v), 2) for v in meta["popup_rect"]]
    if state_spec.group != "layers":
        return None
    if state_spec.popup_region:
        found = select_node((a11y_doc or {}).get("nodes") or [], state_spec.popup_region)
        if found.get("found") and valid_bounds(found.get("bounds")):
            return [round(float(v), 2) for v in found["bounds"]]
    return None


def find_rename_bounds(state_spec, a11y_doc=None, meta=None):
    if isinstance(meta, dict) and valid_bounds(meta.get("rename_rect")):
        return [round(float(v), 2) for v in meta["rename_rect"]]
    if state_spec.input_region:
        found = select_node((a11y_doc or {}).get("nodes") or [], state_spec.input_region)
        if found.get("found") and valid_bounds(found.get("bounds")):
            return [round(float(v), 2) for v in found["bounds"]]
    return None


def find_target_bounds(state_spec, a11y_doc=None, meta=None):
    if state_spec.popup_region:
        return find_popup_bounds(state_spec, a11y_doc, meta)
    if state_spec.group != "layers":
        rect = (meta or {}).get("target_rect")
        return [round(float(v), 2) for v in rect] if valid_bounds(rect) else None
    if state_spec.input_region:
        rename = find_rename_bounds(state_spec, a11y_doc, meta)
        if rename is not None:
            return rename
    if isinstance(meta, dict) and valid_bounds(meta.get("target_rect")):
        return [round(float(v), 2) for v in meta["target_rect"]]
    nodes = (a11y_doc or {}).get("nodes") or []
    for query in (state_spec.target_query, state_spec.fallback_target):
        if not query:
            continue
        found = select_node(nodes, query)
        if found.get("found") and valid_bounds(found.get("bounds")):
            return [round(float(v), 2) for v in found["bounds"]]
    return None


def sample_role_colors(
    gtk_img,
    gpu_img,
    theme,
    state_spec,
    scale,
    gtk_panel_rect,
    gpu_panel_rect,
    gtk_target_rect,
    gpu_target_rect,
    gtk_a11y,
    gpu_a11y,
    text_matches,
    baseline_gtk_img=None,
    baseline_gpu_img=None,
    baseline_target_rects=None,
    gtk_popup_rect=None,
    gpu_popup_rect=None,
    gtk_rename_rect=None,
    gpu_rename_rect=None,
):
    roles = {}
    if state_spec.group != "layers":
        roles["active_control_fill"] = compare_color_samples(
            sample_interior_mode(gtk_img, gtk_target_rect, scale), sample_interior_mode(gpu_img, gpu_target_rect, scale))
        if state_spec.popup_region:
            roles["popup_surface"] = compare_color_samples(
                sample_interior_mode(gtk_img, gtk_popup_rect, scale), sample_interior_mode(gpu_img, gpu_popup_rect, scale))
        return roles

    def surface_sample(img, rect):
        if not valid_bounds(rect):
            return None
        return sample_point_median(
            img,
            (rect[0] + rect[2] * 0.82) * scale,
            (rect[1] + rect[3] * 0.85) * scale,
            radius=2,
        )

    def strip_sample(img, rect):
        if not valid_bounds(rect):
            return None
        return sample_point_median(
            img,
            (rect[0] + rect[2] * 0.88) * scale,
            (rect[1] + min(14.0, rect[3] * 0.08)) * scale,
            radius=2,
        )

    roles["layers_surface"] = compare_color_samples(
        surface_sample(gtk_img, gtk_panel_rect),
        surface_sample(gpu_img, gpu_panel_rect),
    )
    roles["layers_tab_strip"] = compare_color_samples(
        strip_sample(gtk_img, gtk_panel_rect),
        strip_sample(gpu_img, gpu_panel_rect),
    )

    layer_text = next((row for row in text_matches if row["in_layers"]), text_matches[0] if text_matches else None)
    if layer_text is not None:
        roles["text_ink"] = compare_color_samples(
            sample_extreme_ink(gtk_img, layer_text["gtk_bounds"], scale, theme),
            sample_extreme_ink(gpu_img, layer_text["gpu_bounds"], scale, theme),
        )
        roles["text_ink"]["label"] = layer_text["text"]
    else:
        roles["text_ink"] = compare_color_samples(None, None)

    roles["accent"] = compare_color_samples(
        sample_accent_pixel(gtk_img, gtk_panel_rect, scale),
        sample_accent_pixel(gpu_img, gpu_panel_rect, scale),
    )

    def control_fill(img, rect):
        return sample_interior_mode(img, rect, scale, inset_x_frac=0.15, inset_y_frac=0.15)

    gtk_ctrl_fill = control_fill(gtk_img, gtk_target_rect)
    gpu_ctrl_fill = control_fill(gpu_img, gpu_target_rect)
    roles["active_control_fill"] = compare_color_samples(gtk_ctrl_fill, gpu_ctrl_fill)

    if state_spec.compare_against_default and baseline_gtk_img is not None and baseline_gpu_img is not None:
        base_rects = baseline_target_rects if baseline_target_rects is not None else (gtk_target_rect, gpu_target_rect)
        gtk_shift = compute_shift_delta(control_fill(baseline_gtk_img, base_rects[0]), gtk_ctrl_fill)
        gpu_shift = compute_shift_delta(control_fill(baseline_gpu_img, base_rects[1]), gpu_ctrl_fill)
        shift_diff = None
        if gtk_shift is not None and gpu_shift is not None:
            shift_diff = [b - a for a, b in zip(gtk_shift["delta_rgb"], gpu_shift["delta_rgb"])]
        roles["state_overlay_shift"] = {
            "gtk_shift": gtk_shift,
            "gpu_shift": gpu_shift,
            "shift_delta_rgb": shift_diff,
        }

    if state_spec.popup_region:
        roles["popup_surface"] = compare_color_samples(
            sample_interior_mode(gtk_img, gtk_popup_rect, scale),
            sample_interior_mode(gpu_img, gpu_popup_rect, scale),
        )

    if state_spec.input_region:
        gtk_i_rect = gtk_rename_rect
        if not valid_bounds(gtk_i_rect):
            gtk_inp = select_node((gtk_a11y or {}).get("nodes") or [], state_spec.input_region)
            gtk_i_rect = gtk_inp.get("bounds") if gtk_inp.get("found") else None
        gpu_i_rect = gpu_rename_rect
        if not valid_bounds(gpu_i_rect):
            gpu_inp = select_node((gpu_a11y or {}).get("nodes") or [], state_spec.input_region)
            gpu_i_rect = gpu_inp.get("bounds") if gpu_inp.get("found") else None
        roles["rename_input_fill"] = compare_color_samples(
            sample_interior_mode(gtk_img, gtk_i_rect, scale, inset_x_frac=0.1, inset_y_frac=0.15),
            sample_interior_mode(gpu_img, gpu_i_rect, scale, inset_x_frac=0.1, inset_y_frac=0.15),
        )

    return roles


def _flat_interior_mask(arr):
    padded = np.pad(arr, ((1, 1), (1, 1), (0, 0)), mode="edge")
    flat = np.ones(arr.shape[:2], dtype=bool)
    for dy in (-1, 0, 1):
        for dx in (-1, 0, 1):
            if dy == 0 and dx == 0:
                continue
            neighbor = padded[1 + dy : 1 + dy + arr.shape[0], 1 + dx : 1 + dx + arr.shape[1]]
            flat &= np.all(neighbor == arr, axis=2)
    return flat


def compute_image_diff(gtk_img, gpu_img, channel_tolerance=2):
    a = gtk_img.convert("RGB")
    b = gpu_img.convert("RGB")
    if a.size != b.size:
        return {
            "dimensions_match": False,
            "gtk_size": list(a.size),
            "gpu_size": list(b.size),
            "pixels": None,
            "exact_diff_pixels": None,
            "exact_diff_pct": None,
            "tolerated_diff_pixels": None,
            "tolerated_diff_pct": None,
            "flat_pixels": None,
            "flat_diff_pixels": None,
            "flat_diff_pct": None,
            "flat_max_channel_error": None,
            "flat_exact_match": None,
            "edge_pixels": None,
            "edge_exact_diff_pixels": None,
            "edge_tolerated_diff_pixels": None,
            "edge_tolerated_diff_pct": None,
            "effective_diff_pixels": None,
            "effective_diff_pct": None,
            "channel_tolerance": channel_tolerance,
            "rmse": None,
            "mean_abs_error": None,
            "max_channel_error": None,
            "diff_bbox": None,
        }

    arr_a = np.asarray(a, dtype=np.int16)
    arr_b = np.asarray(b, dtype=np.int16)
    abs_diff = np.abs(arr_a - arr_b)
    max_per_pixel = np.max(abs_diff, axis=2)
    pixels = int(a.width * a.height)
    exact_diff_pixels = int(np.count_nonzero(max_per_pixel > 0))
    tolerated_diff_pixels = int(np.count_nonzero(max_per_pixel > channel_tolerance))
    flat_mask = _flat_interior_mask(arr_a)
    edge_mask = ~flat_mask
    flat_pixels = int(np.count_nonzero(flat_mask))
    edge_pixels = int(np.count_nonzero(edge_mask))
    flat_diff_pixels = int(np.count_nonzero(flat_mask & (max_per_pixel > 0)))
    flat_max_err = int(np.max(max_per_pixel[flat_mask])) if flat_pixels else None
    edge_exact_diff_pixels = int(np.count_nonzero(edge_mask & (max_per_pixel > 0)))
    edge_tolerated_diff_pixels = int(np.count_nonzero(edge_mask & (max_per_pixel > channel_tolerance)))
    effective_diff_pixels = flat_diff_pixels + edge_tolerated_diff_pixels
    rmse = float(math.sqrt(float(np.mean(abs_diff.astype(np.float64) ** 2))))
    mean_abs = [round(float(np.mean(abs_diff[:, :, c])), 4) for c in range(3)]
    max_err = int(np.max(max_per_pixel)) if pixels else 0

    diff_img = ImageChops.difference(a, b)
    bbox = diff_img.getbbox()
    return {
        "dimensions_match": True,
        "gtk_size": list(a.size),
        "gpu_size": list(b.size),
        "pixels": pixels,
        "exact_diff_pixels": exact_diff_pixels,
        "exact_diff_pct": round(100.0 * exact_diff_pixels / pixels, 4) if pixels else 0.0,
        "tolerated_diff_pixels": tolerated_diff_pixels,
        "tolerated_diff_pct": round(100.0 * tolerated_diff_pixels / pixels, 4) if pixels else 0.0,
        "flat_pixels": flat_pixels,
        "flat_diff_pixels": flat_diff_pixels,
        "flat_diff_pct": round(100.0 * flat_diff_pixels / flat_pixels, 4) if flat_pixels else None,
        "flat_max_channel_error": flat_max_err,
        "flat_exact_match": (flat_diff_pixels == 0) if flat_pixels else None,
        "edge_pixels": edge_pixels,
        "edge_exact_diff_pixels": edge_exact_diff_pixels,
        "edge_tolerated_diff_pixels": edge_tolerated_diff_pixels,
        "edge_tolerated_diff_pct": round(100.0 * edge_tolerated_diff_pixels / edge_pixels, 4) if edge_pixels else None,
        "effective_diff_pixels": effective_diff_pixels,
        "effective_diff_pct": round(100.0 * effective_diff_pixels / pixels, 4) if pixels else 0.0,
        "channel_tolerance": channel_tolerance,
        "rmse": round(rmse, 4),
        "mean_abs_error": mean_abs,
        "max_channel_error": max_err,
        "diff_bbox": list(bbox) if bbox else None,
    }


def save_pair_sheet(gtk_img, gpu_img, pair_path, diff_path=None, label=""):
    a = gtk_img.convert("RGB")
    b = gpu_img.convert("RGB")
    header_h = 32
    max_h = max(a.height, b.height)
    equal = a.size == b.size
    diff_img = ImageChops.difference(a, b) if equal else None
    amplified = None
    if diff_img is not None:
        if diff_path is not None:
            diff_path.parent.mkdir(parents=True, exist_ok=True)
            diff_img.save(diff_path)
        amplified = diff_img.point(lambda v: min(255, v * 4))

    total_w = a.width + b.width + (amplified.width if amplified is not None else 0)
    sheet = Image.new("RGB", (total_w, max_h + header_h), (24, 24, 28))
    draw = ImageDraw.Draw(sheet)
    prefix = f"{label} | " if label else ""
    draw.text((8, 9), f"{prefix}GTK {a.width}x{a.height}", fill=(240, 240, 245))
    draw.text((a.width + 8, 9), f"GPU {b.width}x{b.height}", fill=(240, 240, 245))
    sheet.paste(a, (0, header_h))
    sheet.paste(b, (a.width, header_h))
    if amplified is not None:
        draw.text((a.width + b.width + 8, 9), "Diff (4x)", fill=(255, 160, 140))
        sheet.paste(amplified, (a.width + b.width, header_h))
    pair_path.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(pair_path)
    return equal


def _crop_image(image, rect, scale=1.0):
    if not valid_bounds(rect):
        return None
    x0 = max(0, int(math.floor(rect[0] * scale)))
    y0 = max(0, int(math.floor(rect[1] * scale)))
    x1 = min(image.width, int(math.ceil((rect[0] + rect[2]) * scale)))
    y1 = min(image.height, int(math.ceil((rect[1] + rect[3]) * scale)))
    if x1 <= x0 or y1 <= y0:
        return None
    return image.convert("RGB").crop((x0, y0, x1, y1))


def analyze_region_crop(
    gtk_img,
    gpu_img,
    gtk_rect,
    gpu_rect,
    scale,
    crop_path,
    diff_path,
    label,
    channel_tolerance=2,
):
    if not valid_bounds(gtk_rect) or not valid_bounds(gpu_rect):
        return None
    crop_a = _crop_image(gtk_img, gtk_rect, scale)
    crop_b = _crop_image(gpu_img, gpu_rect, scale)
    if crop_a is None or crop_b is None:
        return None
    common_w = min(crop_a.width, crop_b.width)
    common_h = min(crop_a.height, crop_b.height)
    overlap_diff = compute_image_diff(
        crop_a.crop((0, 0, common_w, common_h)),
        crop_b.crop((0, 0, common_w, common_h)),
        channel_tolerance=channel_tolerance,
    )
    equal = save_pair_sheet(crop_a, crop_b, crop_path, diff_path if crop_a.size == crop_b.size else None, label=label)
    return {
        "gtk_rect": gtk_rect,
        "gpu_rect": gpu_rect,
        "rect_delta": _rect_delta(gtk_rect, gpu_rect),
        "crop_size_match": equal,
        "gtk_crop_size": list(crop_a.size),
        "gpu_crop_size": list(crop_b.size),
        "overlap_diff": overlap_diff,
        "crop_png": str(crop_path),
        "diff_png": str(diff_path) if equal else None,
    }


def _read_json(path):
    path = Path(path)
    if not path.is_file():
        return None
    try:
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None


def _load_manifest_rows(theme_dir):
    manifest = Path(theme_dir) / "manifest.jsonl"
    rows = {}
    if not manifest.is_file():
        return rows
    for line in manifest.read_text().splitlines():
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except ValueError:
            continue
        if not isinstance(row, dict):
            continue
        state = row.get("state")
        if state:
            rows[state] = row
    return rows


def _normalize_fixture(value):
    if value is None:
        return "none"
    text = str(value).strip()
    if not text or text.lower() == "none":
        return "none"
    return str(Path(text))


def _parse_logical_size(raw):
    if not isinstance(raw, (list, tuple)) or len(raw) != 2:
        return None
    if not all(_is_number(v) and float(v) > 0 for v in raw):
        return None
    return [int(round(float(raw[0]))), int(round(float(raw[1])))]


def _parse_scale(raw):
    if not _is_number(raw) or float(raw) <= 0:
        return None
    return round(float(raw), 4)


def inspect_expected_cell(
    base_dir,
    host,
    theme,
    state,
    expected_run_id=None,
    expected_size=None,
    expected_scale=None,
    expected_fixture=None,
):
    theme_dir = Path(base_dir) / host / theme
    manifest_rows = _load_manifest_rows(theme_dir)
    sidecar = _read_json(theme_dir / f"{state}.meta.json")
    default_png = theme_dir / f"{state}.png"
    row = manifest_rows.get(state)

    result = {
        "host": host,
        "theme": theme,
        "state": state,
        "valid": False,
        "status": "missing",
        "reasons": [],
        "stale_sidecar": False,
        "truncated": False,
        "run_id": None,
        "capture": None,
    }

    if row is None:
        result["reasons"].append("manifest_missing")
        if sidecar is not None or default_png.is_file():
            result["stale_sidecar"] = True
            result["reasons"].append("stale_sidecar_without_manifest")
        return result

    for field, expected in (("host", host), ("theme", theme), ("state", state)):
        if row.get(field) != expected:
            result["reasons"].append(f"{field}_identity_mismatch")
    row_status = row.get("status")
    row_run_id = (str(row["run_id"]).strip() or None) if row.get("run_id") is not None else None
    result["status"] = str(row_status) if row_status is not None else "missing_status"
    result["run_id"] = row_run_id

    if isinstance(sidecar, dict):
        sidecar_status = sidecar.get("status")
        sidecar_run_id = (str(sidecar["run_id"]).strip() or None) if sidecar.get("run_id") is not None else None
        if row_status != "captured" and sidecar_status == "captured":
            result["stale_sidecar"] = True
            result["reasons"].append("stale_captured_sidecar")
        elif row_status == "captured":
            if sidecar_status is not None and sidecar_status != "captured":
                result["stale_sidecar"] = True
                result["reasons"].append("sidecar_status_mismatch")
            if row_run_id is not None and sidecar_run_id is not None and sidecar_run_id != row_run_id:
                result["stale_sidecar"] = True
                result["reasons"].append("sidecar_run_id_mismatch")

    if row_run_id is None:
        result["reasons"].append("missing_run_id")
    if expected_run_id is not None and row_run_id != expected_run_id:
        result["reasons"].append("run_id_mismatch")

    if row_status != "captured":
        if default_png.is_file() and not result["stale_sidecar"]:
            result["stale_sidecar"] = True
            result["reasons"].append("stale_png_with_non_captured_manifest")
        result["reasons"].append(f"status_{result['status']}")
        return result

    png_path = theme_dir / f"{state}.png"
    if not png_path.is_file():
        result["reasons"].append("missing_png")
        return result

    try:
        with Image.open(png_path) as probe_img:
            actual_px = list(probe_img.size)
    except OSError:
        result["reasons"].append("unreadable_png")
        return result

    scale = _parse_scale(row.get("scale"))
    logical_size = _parse_logical_size(row.get("logical_size"))
    if scale is None:
        result["reasons"].append("missing_scale")
    if logical_size is None:
        result["reasons"].append("missing_logical_size")
    if scale is not None and logical_size is not None:
        exp_px = [int(round(logical_size[0] * scale)), int(round(logical_size[1] * scale))]
        if abs(actual_px[0] - exp_px[0]) > 1 or abs(actual_px[1] - exp_px[1]) > 1:
            result["reasons"].append("png_dimensions_mismatch")
    if expected_scale is not None and scale is not None and abs(scale - float(expected_scale)) > 1e-6:
        result["reasons"].append("expected_scale_mismatch")
    if expected_size is not None and logical_size is not None and logical_size != list(expected_size):
        result["reasons"].append("expected_viewport_mismatch")
    if "fixture" not in row:
        result["reasons"].append("fixture_missing")
    if expected_fixture is not None:
        if _normalize_fixture(row.get("fixture")) != _normalize_fixture(expected_fixture):
            result["reasons"].append("expected_fixture_mismatch")

    a11y_path = theme_dir / f"{state}.a11y.json"
    a11y = _read_json(a11y_path)
    a11y_info = a11y_completeness(a11y)
    if row.get("a11y_ok") is not True:
        result["reasons"].append("a11y_failed")
    if not a11y_info["available"]:
        result["reasons"].append(f"a11y_{a11y_info['reason']}")
    elif a11y_info["truncated"]:
        result["truncated"] = True
        result["reasons"].append("a11y_truncated")

    state_spec = STATE_SPECS.get(state)
    if state_spec is not None and state_spec.group == "layers" and a11y_info["available"]:
        nodes = a11y.get("nodes") or []
        if state_spec.popup_region:
            if row.get("menu_popup_mapped") is False:
                result["reasons"].append("popup_not_mapped")
            if find_popup_bounds(state_spec, a11y, row) is None:
                result["reasons"].append("popup_bounds_missing")
        elif state_spec.action == "press":
            if row.get("menu_popup_mapped") is True:
                result["reasons"].append("unexpected_popup_mapped")
            elif select_node(nodes, "blend-menu").get("found"):
                result["reasons"].append("unexpected_popup_mapped")
        if state_spec.input_region:
            if row.get("rename_focused") is False or row.get("rename_editable") is False:
                result["reasons"].append("rename_not_focused_editable")
            rename_node = select_node(nodes, state_spec.input_region)
            if find_rename_bounds(state_spec, a11y, row) is None:
                result["reasons"].append("rename_bounds_missing")
            elif rename_node.get("found"):
                r_states = set(rename_node.get("states") or [])
                if r_states and not ("focused" in r_states and "editable" in r_states):
                    if not (row.get("rename_focused") is True and row.get("rename_editable") is True):
                        result["reasons"].append("rename_not_focused_editable")

    inventory = _read_json(theme_dir / f"{state}.inventory.json")
    if not result["reasons"]:
        result["valid"] = True
        result["capture"] = {
            "host": host,
            "theme": theme,
            "state": state,
            "png": png_path,
            "actual_px": actual_px,
            "scale": scale,
            "logical_size": logical_size,
            "meta": row,
            "a11y": a11y,
            "inventory": inventory,
            "journey": _read_json(theme_dir / f"{state}.journey.json"),
        }
    return result


def discover_host_captures(base_dir, host):
    host_dir = Path(base_dir) / host
    captures = {}
    if not host_dir.is_dir():
        return captures
    for theme_dir in sorted(host_dir.iterdir()):
        if not theme_dir.is_dir() or theme_dir.name not in VALID_THEMES:
            continue
        theme = theme_dir.name
        manifest_rows = _load_manifest_rows(theme_dir)
        seen_states = set(manifest_rows) | {p.stem for p in sorted(theme_dir.glob("*.png"))}
        for state in sorted(seen_states):
            if not STATE_SLUG_RE.fullmatch(state):
                continue
            row = manifest_rows.get(state)
            if row is not None:
                if row.get("status") != "captured":
                    continue
                meta = row
            else:
                meta = _read_json(theme_dir / f"{state}.meta.json") or {}
                if meta.get("status") not in (None, "captured"):
                    continue
            png_path = theme_dir / f"{state}.png"
            if not png_path.is_file():
                continue
            a11y = _read_json(theme_dir / f"{state}.a11y.json")
            inventory = _read_json(theme_dir / f"{state}.inventory.json")
            captures[(theme, state)] = {
                "host": host,
                "theme": theme,
                "state": state,
                "png": png_path,
                "meta": meta,
                "a11y": a11y,
                "inventory": inventory,
            }
    return captures


def render_markdown_report(report):
    acq = report.get("acquisition") or {}
    lines = [
        "# GTK vs GPU Parity Report",
        "",
        f"- Generated: `{report['generated_at']}`",
        f"- Capture root: `{report['capture_dir']}`",
        f"- Run ID: `{acq.get('run_id') or 'none'}`",
        f"- Acquisition complete: `{acq.get('complete')}`",
        f"- Channel tolerance: `{report['channel_tolerance']}`",
        f"- Pairs analyzed: `{len(report['pairs'])}`",
        "",
        "## Summary",
        "",
        "| Theme | State | Exact Diff % | Flat Diff % | Edge Tol % | RMSE | Region Crop Diff % | Matched A11y | Missing GPU | Ambiguous | Max Bounds Δ | Cursor (Exp / GTK / GPU) | Sheet |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |",
    ]

    for pair in report["pairs"]:
        img = pair["image_diff"]
        exact_pct = f"{img['exact_diff_pct']:.2f}%" if img["exact_diff_pct"] is not None else "size mismatch"
        flat_pct = f"{img['flat_diff_pct']:.2f}%" if img.get("flat_diff_pct") is not None else "—"
        edge_pct = f"{img['edge_tolerated_diff_pct']:.2f}%" if img.get("edge_tolerated_diff_pct") is not None else "—"
        rmse = f"{img['rmse']:.2f}" if img["rmse"] is not None else "—"
        layers_crop = pair.get("layers_crop") or pair.get("active_crop")
        crop_pct = (
            f"{layers_crop['overlap_diff']['effective_diff_pct']:.2f}%"
            if layers_crop and layers_crop["overlap_diff"].get("effective_diff_pct") is not None
            else "—"
        )
        a11y = pair["a11y"]
        matched_str = str(a11y["matched_count"]) if a11y.get("matched_count") is not None else "unavailable"
        missing_str = str(a11y["total_missing_on_gpu_count"]) if a11y.get("total_missing_on_gpu_count") is not None else "unavailable"
        ambig_str = str(a11y["ambiguous_count"]) if a11y.get("ambiguous_count") is not None else "unavailable"
        delta_str = f"{a11y['max_abs_delta']:.2f}" if a11y.get("max_abs_delta") is not None else "unavailable"
        cursor = pair["cursor"]
        cur_str = f"{cursor.get('expected') or '—'} / {cursor['gtk']} / {cursor['gpu']} ({cursor['status']})"
        rel_pair = Path(pair["pair_png"]).name
        lines.append(
            f"| {pair['theme']} | `{pair['state']}` | {exact_pct} | {flat_pct} | {edge_pct} | {rmse} | {crop_pct} | "
            f"{matched_str} | {missing_str} | {ambig_str} | {delta_str} | "
            f"`{cur_str}` | `{rel_pair}` |"
        )

    if not acq.get("complete", True):
        lines.extend(["", "## Acquisition Failures", ""])
        if acq.get("missing_both"):
            lines.append("- Missing on both hosts: " + ", ".join(f"`{t}/{s}`" for t, s in acq["missing_both"]))
        if acq.get("skipped_cells"):
            lines.append(
                "- Skipped cells: "
                + ", ".join(f"`{c['host']}/{c['theme']}/{c['state']}` ({c['status']})" for c in acq["skipped_cells"])
            )
        if acq.get("truncated_cells"):
            lines.append(
                "- Truncated a11y cells: "
                + ", ".join(f"`{c['host']}/{c['theme']}/{c['state']}`" for c in acq["truncated_cells"])
            )
        if acq.get("stale_cells"):
            lines.append(
                "- Stale sidecar cells: "
                + ", ".join(f"`{c['host']}/{c['theme']}/{c['state']}`" for c in acq["stale_cells"])
            )
        if acq.get("pair_failures"):
            for pf in acq["pair_failures"]:
                lines.append(f"- Pair failure `{pf['theme']}/{pf['state']}`: `{', '.join(pf['reasons'])}`")
        if acq.get("issues"):
            for issue in acq["issues"][:25]:
                lines.append(f"- Issue: `{issue}`")

    unpaired = report.get("unpaired") or {}
    if unpaired.get("gtk_only") or unpaired.get("gpu_only"):
        lines.extend(["", "## Unpaired Captures", ""])
        if unpaired.get("gtk_only"):
            lines.append("- GTK only: " + ", ".join(f"`{t}/{s}`" for t, s in unpaired["gtk_only"]))
        if unpaired.get("gpu_only"):
            lines.append("- GPU only: " + ", ".join(f"`{t}/{s}`" for t, s in unpaired["gpu_only"]))

    for pair in report["pairs"]:
        lines.extend(["", f"## {pair['theme']} / `{pair['state']}`", ""])
        cursor = pair["cursor"]
        lines.append(
            f"- Cursor: expected `{cursor.get('expected')}` | GTK `{cursor['gtk']}` vs GPU `{cursor['gpu']}` "
            f"(status: `{cursor['status']}`, matched: `{cursor['matched']}`)"
        )
        if pair.get("layers_crop"):
            lc = pair["layers_crop"]
            rd = lc["rect_delta"]
            lines.append(
                f"- Layers panel bounds: GTK `{lc['gtk_rect']}` vs GPU `{lc['gpu_rect']}` "
                f"(dx={rd['dx']}, dy={rd['dy']}, dw={rd['dw']}, dh={rd['dh']})"
            )
        if pair.get("opener_crop"):
            oc = pair["opener_crop"]
            rd = oc["rect_delta"]
            lines.append(
                f"- Opener bounds: GTK `{oc['gtk_rect']}` vs GPU `{oc['gpu_rect']}` "
                f"(dx={rd['dx']}, dy={rd['dy']}, dw={rd['dw']}, dh={rd['dh']})"
            )
        if pair.get("menu_crop"):
            mc = pair["menu_crop"]
            rd = mc["rect_delta"]
            lines.append(
                f"- Menu surface bounds: GTK `{mc['gtk_rect']}` vs GPU `{mc['gpu_rect']}` "
                f"(dx={rd['dx']}, dy={rd['dy']}, dw={rd['dw']}, dh={rd['dh']})"
            )

        journey = pair.get("journey")
        if journey is not None:
            lines.append(f"- Native observations: GTK `{journey.get('gtk')}`; GPU `{journey.get('gpu')}`")
            if "value_delta" in journey:
                lines.append(f"- Numeric value difference: `{journey['value_delta']}`; change difference: `{journey['change_delta']}`")
        roles = pair.get("role_colors") or {}
        if roles:
            lines.extend(["", "### Role Colors", "", "| Role | GTK | GPU | ΔRGB | Exact | ΔE |", "| --- | --- | --- | --- | --- | ---: |"])
            for role_name, entry in roles.items():
                if role_name == "state_overlay_shift":
                    g_sh = entry.get("gtk_shift")
                    b_sh = entry.get("gpu_shift")
                    g_txt = str(g_sh["delta_rgb"]) if g_sh else "—"
                    b_txt = str(b_sh["delta_rgb"]) if b_sh else "—"
                    diff_txt = str(entry.get("shift_delta_rgb")) if entry.get("shift_delta_rgb") is not None else "—"
                    lines.append(f"| `{role_name}` | `{g_txt}` | `{b_txt}` | `{diff_txt}` | — | — |")
                    continue
                g_hex = entry["gtk"]["hex"] if entry.get("gtk") else "—"
                b_hex = entry["gpu"]["hex"] if entry.get("gpu") else "—"
                d_rgb = str(entry["delta_rgb"]) if entry.get("delta_rgb") is not None else "—"
                exact_txt = str(entry.get("exact_match")) if entry.get("exact_match") is not None else "—"
                d_e = f"{entry['delta_e']:.2f}" if entry.get("delta_e") is not None else "—"
                lines.append(f"| `{role_name}` | `{g_hex}` | `{b_hex}` | `{d_rgb}` | `{exact_txt}` | {d_e} |")

        matched_controls = pair["a11y"]["matched"]
        if matched_controls:
            lines.extend(
                [
                    "",
                    "### Matched A11y Controls (Top Bounds Deltas)",
                    "",
                    "| Control | Role | Match | GTK Bounds | GPU Bounds | dx | dy | dw | dh |",
                    "| --- | --- | --- | --- | --- | ---: | ---: | ---: | ---: |",
                ]
            )
            for row in matched_controls[:20]:
                d = row["delta"]
                lines.append(
                    f"| {row['name']} | `{row['role']}` | `{row['match_kind']}` | `{row['gtk_bounds']}` | "
                    f"`{row['gpu_bounds']}` | {d['dx']:.2f} | {d['dy']:.2f} | {d['dw']:.2f} | {d['dh']:.2f} |"
                )

        missing = pair["a11y"]["missing_on_gpu"]
        extra = pair["a11y"]["extra_on_gpu"]
        ambiguous = pair["a11y"]["ambiguous"]
        if missing:
            names = ", ".join(f"`{m['name']}` ({m['role']})" for m in missing[:15])
            lines.extend(["", f"- Missing actionable nodes on GPU ({len(missing)}): {names}"])
        if extra:
            names = ", ".join(f"`{m['name']}` ({m['role']})" for m in extra[:15])
            lines.extend(["", f"- Extra actionable nodes on GPU ({len(extra)}): {names}"])
        if ambiguous:
            items = ", ".join(
                f"`{a['name']}` ({a['role']}: GTK {a['gtk_count']} vs GPU {a['gpu_count']}, delta {a['count_delta']:+d})"
                for a in ambiguous[:15]
            )
            lines.extend(["", f"- Ambiguous multiplicity mismatches ({len(ambiguous)}): {items}"])

        text_extents = pair.get("text_extents") or []
        if text_extents:
            lines.extend(
                [
                    "",
                    "### Matched Text Extents",
                    "",
                    "| Text | Occ | GTK Bounds | GPU Bounds | dx | dy | Baseline Δy | Swapped |",
                    "| --- | ---: | --- | --- | ---: | ---: | ---: | --- |",
                ]
            )
            for row in text_extents[:15]:
                d = row["delta"]
                b_dy = f"{row['baseline_dy']:.2f} ({row['gtk_baseline_kind']})" if row.get("baseline_dy") is not None else "—"
                lines.append(
                    f"| {row['text']} | {row['occurrence_index']} | `{row['gtk_bounds']}` | `{row['gpu_bounds']}` | "
                    f"{d['dx']:.2f} | {d['dy']:.2f} | {b_dy} | `{row['position_swapped']}` |"
                )

    return "\n".join(lines) + "\n"


def clock_current(text, timestamp_ms, offset_minutes):
    if not isinstance(text, str) or not _is_number(timestamp_ms) or timestamp_ms <= 0:
        return None
    zone = datetime.timezone(datetime.timedelta(minutes=offset_minutes))
    instant = datetime.datetime.fromtimestamp(timestamp_ms / 1000, zone)
    for delta in (-1, 0, 1):
        sample = instant + datetime.timedelta(minutes=delta)
        if text.strip().casefold() in (sample.strftime("%H:%M"), sample.strftime("%I:%M %p").lstrip("0").casefold()):
            return True
    return False


def compare_directory(
    capture_dir,
    out_dir=None,
    themes=None,
    states=None,
    hosts=None,
    run_id=None,
    expected_size=None,
    expected_scale=None,
    expected_fixture=None,
    expected_reduced_motion=None,
    channel_tolerance=2,
):
    capture_dir = Path(capture_dir).resolve()
    explicit_out = out_dir is not None
    out_dir = capture_dir if out_dir is None else Path(out_dir).resolve()
    run_meta = _read_json(capture_dir / "run.json") if capture_dir.is_dir() else None

    expected_hosts = list(hosts) if hosts is not None else list((run_meta or {}).get("hosts") or DEFAULT_HOSTS)
    expected_themes = list(themes) if themes is not None else list((run_meta or {}).get("themes") or DEFAULT_THEMES)
    expected_states = [s.name for s in resolve_states(states if states is not None else (run_meta or {}).get("states") or DEFAULT_STATES)]
    expected_run_id = run_id if run_id is not None else (run_meta or {}).get("run_id")
    if expected_size is None and isinstance((run_meta or {}).get("size"), (list, tuple)):
        expected_size = _parse_logical_size(run_meta["size"])
    if expected_scale is None and (run_meta or {}).get("scale") is not None:
        expected_scale = _parse_scale(run_meta["scale"])
    if expected_fixture is None and (run_meta or {}).get("fixture") is not None:
        expected_fixture = run_meta["fixture"]
    if expected_reduced_motion is None:
        expected_reduced_motion = (run_meta or {}).get("reduced_motion", True)

    cell_checks = {}
    missing_cells = []
    skipped_cells = []
    truncated_cells = []
    stale_cells = []
    issues = []
    discovered_run_ids = set()

    for host in expected_hosts:
        for theme in expected_themes:
            for state in expected_states:
                check = inspect_expected_cell(
                    capture_dir,
                    host,
                    theme,
                    state,
                    expected_run_id=expected_run_id,
                    expected_size=expected_size,
                    expected_scale=expected_scale,
                    expected_fixture=expected_fixture,
                )
                cell_checks[(host, theme, state)] = check
                if check["run_id"] is not None:
                    discovered_run_ids.add(check["run_id"])
                cell_ref = {
                    "host": host,
                    "theme": theme,
                    "state": state,
                    "status": check["status"],
                    "reasons": list(check["reasons"]),
                }
                if check["stale_sidecar"]:
                    stale_cells.append(cell_ref)
                if check["truncated"]:
                    truncated_cells.append(cell_ref)
                if not check["valid"]:
                    if check["status"] == "missing":
                        missing_cells.append(cell_ref)
                    elif check["status"] != "captured":
                        skipped_cells.append(cell_ref)
                    issues.append(f"{host}/{theme}/{state}: {','.join(check['reasons'])}")

    if expected_run_id is None and len(discovered_run_ids) > 1:
        issues.append(f"run_id_mismatch: multiple run IDs {sorted(discovered_run_ids)}")
    resolved_run_id = expected_run_id or (next(iter(discovered_run_ids)) if len(discovered_run_ids) == 1 else None)

    write_outputs = capture_dir.is_dir() or explicit_out
    pairs_dir = out_dir / "pairs"
    crops_dir = pairs_dir / "crops"
    if write_outputs:
        pairs_dir.mkdir(parents=True, exist_ok=True)
        crops_dir.mkdir(parents=True, exist_ok=True)

    valid_gtk = {
        (theme, state): check["capture"]
        for (host, theme, state), check in cell_checks.items()
        if host == "gtk" and check["valid"]
    }
    valid_gpu = {
        (theme, state): check["capture"]
        for (host, theme, state), check in cell_checks.items()
        if host == "gpu" and check["valid"]
    }

    baseline_images = {}
    for theme in expected_themes:
        if (theme, "default") in valid_gtk and (theme, "default") in valid_gpu:
            baseline_images[theme] = (
                Image.open(valid_gtk[(theme, "default")]["png"]).convert("RGB"),
                Image.open(valid_gpu[(theme, "default")]["png"]).convert("RGB"),
            )

    paired_expected = "gtk" in expected_hosts and "gpu" in expected_hosts
    expected_pair_keys = [(theme, state) for theme in expected_themes for state in expected_states] if paired_expected else []
    missing_both = []
    pair_failures = []
    pair_reports = []
    valid_pair_count = 0

    for theme, state in expected_pair_keys:
        g_cap = valid_gtk.get((theme, state))
        b_cap = valid_gpu.get((theme, state))
        if g_cap is None and b_cap is None:
            missing_both.append([theme, state])
            continue
        if g_cap is None or b_cap is None:
            continue

        state_spec = STATE_SPECS.get(
            state,
            StateSpec(name=state, description=state, panel="Layers", action="custom", target_query="layers-panel"),
        )
        g_img = Image.open(g_cap["png"]).convert("RGB")
        b_img = Image.open(b_cap["png"]).convert("RGB")

        p_reasons = []
        g_scale = g_cap["scale"]
        b_scale = b_cap["scale"]
        if abs(g_scale - b_scale) > 1e-6:
            p_reasons.append(f"scale_mismatch({g_scale} vs {b_scale})")
        if g_cap["logical_size"] != b_cap["logical_size"]:
            p_reasons.append(f"viewport_mismatch({g_cap['logical_size']} vs {b_cap['logical_size']})")
        g_fix = _normalize_fixture(g_cap["meta"].get("fixture"))
        b_fix = _normalize_fixture(b_cap["meta"].get("fixture"))
        if g_fix != b_fix:
            p_reasons.append(f"fixture_mismatch({g_fix} vs {b_fix})")
        g_brush = (g_cap["meta"].get("brush_preset") or "").strip()
        b_brush = (b_cap["meta"].get("brush_preset") or "").strip()
        if not g_brush or not b_brush or any(x.casefold() in ("unknown", "unavailable") for x in (g_brush, b_brush)):
            p_reasons.append("brush_unavailable")
        if g_brush.casefold() != b_brush.casefold():
            p_reasons.append(f"brush_mismatch({g_brush or 'missing'} vs {b_brush or 'missing'})")

        scale = g_scale
        pair_png = pairs_dir / f"{theme}-{state}.png"
        diff_png = pairs_dir / f"{theme}-{state}-diff.png"
        equal_size = save_pair_sheet(g_img, b_img, pair_png, diff_png, label=f"{theme}/{state}") if write_outputs else (g_img.size == b_img.size)
        img_diff = compute_image_diff(g_img, b_img, channel_tolerance=channel_tolerance)
        if not img_diff["dimensions_match"]:
            p_reasons.append("image_dimensions_mismatch")

        gtk_panel_rect = find_panel_bounds(state_spec.panel, g_cap["a11y"], g_cap["inventory"], g_cap["meta"])
        gpu_panel_rect = find_panel_bounds(state_spec.panel, b_cap["a11y"], b_cap["inventory"], b_cap["meta"])
        gtk_opener_rect = find_opener_bounds(state_spec, g_cap["a11y"], g_cap["meta"])
        gpu_opener_rect = find_opener_bounds(state_spec, b_cap["a11y"], b_cap["meta"])
        gtk_popup_rect = find_popup_bounds(state_spec, g_cap["a11y"], g_cap["meta"])
        gpu_popup_rect = find_popup_bounds(state_spec, b_cap["a11y"], b_cap["meta"])
        gtk_rename_rect = find_rename_bounds(state_spec, g_cap["a11y"], g_cap["meta"])
        gpu_rename_rect = find_rename_bounds(state_spec, b_cap["a11y"], b_cap["meta"])
        gtk_target_rect = find_target_bounds(state_spec, g_cap["a11y"], g_cap["meta"])
        gpu_target_rect = find_target_bounds(state_spec, b_cap["a11y"], b_cap["meta"])
        if state_spec.compare_against_default:
            def semantic_control_rect(target, cap):
                rect = find_opener_bounds(state_spec, cap["a11y"])
                return rect if valid_bounds(target) and valid_bounds(rect) and _rects_overlap(target, rect) else None

            gtk_target_rect = semantic_control_rect(gtk_target_rect, g_cap)
            gpu_target_rect = semantic_control_rect(gpu_target_rect, b_cap)

        layers_crop = None
        opener_crop = None
        menu_crop = None
        active_crop = None
        if write_outputs and abs(g_scale - b_scale) <= 1e-6:
            layers_crop = analyze_region_crop(
                g_img,
                b_img,
                gtk_panel_rect,
                gpu_panel_rect,
                scale,
                crops_dir / f"{theme}-{state}-layers.png",
                crops_dir / f"{theme}-{state}-layers-diff.png",
                label=f"{theme}/{state}/Layers",
                channel_tolerance=channel_tolerance,
            )
            if state_spec.popup_region:
                if gtk_opener_rect and gpu_opener_rect:
                    opener_crop = analyze_region_crop(
                        g_img,
                        b_img,
                        gtk_opener_rect,
                        gpu_opener_rect,
                        scale,
                        crops_dir / f"{theme}-{state}-opener.png",
                        crops_dir / f"{theme}-{state}-opener-diff.png",
                        label=f"{theme}/{state}/opener",
                        channel_tolerance=channel_tolerance,
                    )
                if gtk_popup_rect and gpu_popup_rect:
                    menu_crop = analyze_region_crop(
                        g_img,
                        b_img,
                        gtk_popup_rect,
                        gpu_popup_rect,
                        scale,
                        crops_dir / f"{theme}-{state}-menu.png",
                        crops_dir / f"{theme}-{state}-menu-diff.png",
                        label=f"{theme}/{state}/menu",
                        channel_tolerance=channel_tolerance,
                    )
                active_crop = menu_crop
            elif gtk_target_rect and gpu_target_rect and gtk_target_rect != gtk_panel_rect:
                active_crop = analyze_region_crop(
                    g_img,
                    b_img,
                    gtk_target_rect,
                    gpu_target_rect,
                    scale,
                    crops_dir / f"{theme}-{state}-active.png",
                    crops_dir / f"{theme}-{state}-active-diff.png",
                    label=f"{theme}/{state}/active",
                    channel_tolerance=channel_tolerance,
                )

        if state_spec.panel and layers_crop is None:
            p_reasons.append("layers_crop_unavailable")
        if state_spec.popup_region and menu_crop is None:
            p_reasons.append("menu_crop_unavailable")
        if state_spec.popup_region and opener_crop is None:
            p_reasons.append("opener_crop_unavailable")
        if (state_spec.compare_against_default or state_spec.input_region or state_spec.group != "layers") and active_crop is None:
            p_reasons.append("active_crop_unavailable")

        gtk_scope = gtk_panel_rect if state_spec.panel else gtk_target_rect
        gpu_scope = gpu_panel_rect if state_spec.panel else gpu_target_rect
        a11y_report = match_a11y_nodes(g_cap["a11y"], b_cap["a11y"], gtk_scope, gpu_scope,
                                      [0, 0, *g_cap["logical_size"]], [0, 0, *b_cap["logical_size"]])
        if not a11y_report["complete"] or a11y_report["max_abs_delta"] is None:
            p_reasons.append("a11y_incomplete")
        if state_spec.group != "layers":
            a11y_report["region_scope"] = a11y_report.pop("layers_scope")
            a11y_report["scope_name"] = state

        text_matches = match_text_extents(
            g_cap["a11y"],
            b_cap["a11y"],
            g_cap["inventory"],
            b_cap["inventory"],
            gtk_scope,
            gpu_scope,
            gtk_img=g_img if abs(g_scale - b_scale) <= 1e-6 else None,
            gpu_img=b_img if abs(g_scale - b_scale) <= 1e-6 else None,
            scale=scale,
            theme=theme,
        )
        base_g, base_b = baseline_images.get(theme, (None, None))
        baseline_target_rects = None
        if state_spec.compare_against_default and base_g is not None and base_b is not None:
            base_caps = (valid_gtk[(theme, "default")], valid_gpu[(theme, "default")])
            if any(base["scale"] != cap["scale"] or base["logical_size"] != cap["logical_size"] or _normalize_fixture(base["meta"].get("fixture")) != _normalize_fixture(cap["meta"].get("fixture")) for base, cap in zip(base_caps, (g_cap, b_cap))):
                p_reasons.append("baseline_configuration_mismatch")
                base_g = base_b = None
            else:
                baseline_target_rects = tuple(find_opener_bounds(state_spec, base["a11y"]) for base in base_caps)
        role_colors = sample_role_colors(
            g_img,
            b_img,
            theme,
            state_spec,
            scale,
            gtk_panel_rect,
            gpu_panel_rect,
            gtk_target_rect,
            gpu_target_rect,
            g_cap["a11y"],
            b_cap["a11y"],
            text_matches,
            baseline_gtk_img=base_g,
            baseline_gpu_img=base_b,
            baseline_target_rects=baseline_target_rects,
            gtk_popup_rect=gtk_popup_rect,
            gpu_popup_rect=gpu_popup_rect,
            gtk_rename_rect=gtk_rename_rect,
            gpu_rename_rect=gpu_rename_rect,
        )
        if state_spec.group != "layers":
            if state in ("header-menu", "header-menu-switch-edit"):
                for label in ("File", "Edit"):
                    target = f"button:{label}"
                    rects = [select_node(cap["a11y"]["nodes"], target).get("bounds") for cap in (g_cap, b_cap)]
                    role_colors[f"header_{label.lower()}_fill"] = compare_color_samples(
                        sample_interior_mode(g_img, rects[0], scale), sample_interior_mode(b_img, rects[1], scale))
        journey_report = None
        if state_spec.group != "layers":
            observations = [cap.get("journey") or {} for cap in (g_cap, b_cap)]
            journey_report = {host: row for host, row in zip(DEFAULT_HOSTS, observations)}
            for host, row, cap in zip(DEFAULT_HOSTS, observations, (g_cap, b_cap)):
                if row.get("run_id") != cap["meta"].get("run_id") or row.get("state") != state:
                    p_reasons.append(f"{host}_native_observation_identity_mismatch")
                if row.get("observed") is not True:
                    p_reasons.append(f"{host}_native_observation_unavailable")
            if any(obs.get("reduced_motion") is not expected_reduced_motion or cap["meta"].get("reduced_motion") is not expected_reduced_motion for cap, obs in zip((g_cap, b_cap), observations)):
                p_reasons.append("reduced_motion_not_confirmed")
            semantic_query = (state_spec.verify_query if state_spec.verify_query.startswith(("popup:", "tooltip:"))
                              else state_spec.target_query if state_spec.group == "p6" else None)
            if semantic_query:
                for host, cap in zip(DEFAULT_HOSTS, (g_cap, b_cap)):
                    if not select_node(cap["a11y"]["nodes"], semantic_query).get("found"):
                        p_reasons.append(f"{host}_capture_state_unconfirmed")
            if state_spec.action == "press" and any(cap["meta"].get("menu_popup_mapped") is True for cap in (g_cap, b_cap)):
                p_reasons.append("unexpected_popup_mapped")
            if state == "fullscreen-status":
                offset = (run_meta or {}).get("utc_offset_minutes", datetime.datetime.now().astimezone().utcoffset().total_seconds() / 60)
                for host, cap, obs in zip(DEFAULT_HOSTS, (g_cap, b_cap), observations):
                    clock = select_node(cap["a11y"]["nodes"], "system-clock")
                    text = clock.get("name") or clock.get("text")
                    obs["clock_text"] = text
                    obs["clock_current"] = clock_current(text, obs.get("captured_unix_ms"), offset)
                    obs["battery_visible"] = select_node(cap["a11y"]["nodes"], "system-battery").get("found", False)
                    if obs["clock_current"] is None:
                        p_reasons.append(f"{host}_clock_observation_unavailable")
            if state_spec.numeric:
                before = [row.get("before_value") for row in observations]
                after = [row.get("after_value") for row in observations]
                restored = [row.get("restored_value") for row in observations]
                if not all(_is_number(v) for v in before + after + restored):
                    p_reasons.append("numeric_observation_unavailable")
                else:
                    if abs(before[0] - before[1]) > 0.01:
                        p_reasons.append("numeric_start_mismatch")
                    journey_report["value_delta"] = round(after[1] - after[0], 4)
                    journey_report["change_delta"] = round((after[1] - before[1]) - (after[0] - before[0]), 4)
                    journey_report["restore_delta"] = [round(value - start, 4) for value, start in zip(restored, before)]
        sources = [cap["meta"].get("cursor_source") for cap in (g_cap, b_cap)]
        cursors = [extract_cursor(cap["meta"], cap["inventory"]) if source == accepted else "unavailable"
                   for cap, source, accepted in zip((g_cap, b_cap), sources, ("gtk_device_surface", "gpu_runtime_applied"))]
        cursor_report = compare_cursors(*cursors, expected_cursor=state_spec.expected_cursor)
        cursor_report["gtk_source"], cursor_report["gpu_source"] = sources

        if (state_spec.expected_cursor or state_spec.group != "layers") and cursor_report["status"] == "unavailable":
            p_reasons.append("cursor_unavailable")
        if state_spec.compare_against_default and (role_colors.get("state_overlay_shift") or {}).get("shift_delta_rgb") is None:
            p_reasons.append("state_overlay_shift_unavailable")

        if p_reasons:
            pair_failures.append({"theme": theme, "state": state, "reasons": p_reasons})
            issues.append(f"pair/{theme}/{state}: {','.join(p_reasons)}")
        else:
            valid_pair_count += 1

        pair_reports.append(
            {
                "theme": theme,
                "state": state,
                "scale": scale,
                "gtk_scale": g_scale,
                "gpu_scale": b_scale,
                "gtk_logical_size": g_cap["logical_size"],
                "gpu_logical_size": b_cap["logical_size"],
                "gtk_fixture": g_fix,
                "gpu_fixture": b_fix,
                "gtk_brush_preset": g_brush or None,
                "gpu_brush_preset": b_brush or None,
                "acquisition_valid": not p_reasons,
                "acquisition_reasons": p_reasons,
                "gtk_png": str(g_cap["png"]),
                "gpu_png": str(b_cap["png"]),
                "pair_png": str(pair_png),
                "diff_png": str(diff_png) if equal_size else None,
                "image_diff": img_diff,
                "layers_crop": layers_crop,
                "opener_crop": opener_crop,
                "menu_crop": menu_crop,
                "active_crop": active_crop,
                "a11y": a11y_report,
                "text_extents": text_matches,
                "role_colors": role_colors,
                "cursor": cursor_report,
                "group": state_spec.group,
                "journey": journey_report,
            }
        )

    discovered_gtk = discover_host_captures(capture_dir, "gtk")
    discovered_gpu = discover_host_captures(capture_dir, "gpu")
    allowed_themes = set(expected_themes)
    allowed_states = set(states) if states is not None else None

    def keep_discovered(key):
        theme, state = key
        if theme not in allowed_themes:
            return False
        if allowed_states is not None and state not in allowed_states:
            return False
        return True

    gtk_disc_keys = {k for k in discovered_gtk if keep_discovered(k)} | set(valid_gtk)
    gpu_disc_keys = {k for k in discovered_gpu if keep_discovered(k)} | set(valid_gpu)
    gtk_only = sorted(gtk_disc_keys - gpu_disc_keys)
    gpu_only = sorted(gpu_disc_keys - gtk_disc_keys)

    expected_cell_count = len(expected_hosts) * len(expected_themes) * len(expected_states)
    captured_cell_count = sum(1 for check in cell_checks.values() if check["valid"])
    expected_pair_count = len(expected_pair_keys)
    acquisition_complete = (
        len(issues) == 0
        and len(missing_both) == 0
        and len(missing_cells) == 0
        and len(skipped_cells) == 0
        and len(truncated_cells) == 0
        and len(stale_cells) == 0
        and len(pair_failures) == 0
        and captured_cell_count == expected_cell_count
        and valid_pair_count == expected_pair_count
    )

    bounds_deltas = [
        p["a11y"]["max_abs_delta"]
        for p in pair_reports
        if p["a11y"].get("max_abs_delta") is not None
    ]
    max_bounds_delta = max(bounds_deltas) if bounds_deltas else None

    acquisition = {
        "complete": acquisition_complete,
        "run_id": resolved_run_id,
        "expected_hosts": expected_hosts,
        "expected_themes": expected_themes,
        "expected_states": expected_states,
        "expected_cell_count": expected_cell_count,
        "captured_cell_count": captured_cell_count,
        "expected_pair_count": expected_pair_count,
        "valid_pair_count": valid_pair_count,
        "missing_both": missing_both,
        "missing_cells": missing_cells,
        "skipped_cells": skipped_cells,
        "truncated_cells": truncated_cells,
        "stale_cells": stale_cells,
        "pair_failures": pair_failures,
        "issues": issues,
    }

    report = {
        "generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "capture_dir": str(capture_dir),
        "out_dir": str(out_dir),
        "channel_tolerance": channel_tolerance,
        "acquisition": acquisition,
        "summary": {
            "run_id": resolved_run_id,
            "acquisition_complete": acquisition_complete,
            "expected_cell_count": expected_cell_count,
            "captured_cell_count": captured_cell_count,
            "expected_pair_count": expected_pair_count,
            "pair_count": len(pair_reports),
            "valid_pair_count": valid_pair_count,
            "gtk_only_count": len(gtk_only),
            "gpu_only_count": len(gpu_only),
            "missing_both_count": len(missing_both),
            "missing_cell_count": len(missing_cells),
            "skipped_cell_count": len(skipped_cells),
            "truncated_cell_count": len(truncated_cells),
            "stale_cell_count": len(stale_cells),
            "pair_failure_count": len(pair_failures),
            "max_rmse": max(
                (p["image_diff"]["rmse"] for p in pair_reports if p["image_diff"]["rmse"] is not None),
                default=None,
            ),
            "max_bounds_delta": max_bounds_delta,
            "acquisition_issues": issues,
        },
        "unpaired": {
            "gtk_only": [list(k) for k in gtk_only],
            "gpu_only": [list(k) for k in gpu_only],
        },
        "pairs": pair_reports,
    }

    if write_outputs:
        (out_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        (out_dir / "report.md").write_text(render_markdown_report(report))
    return report


def build_arg_parser():
    parser = argparse.ArgumentParser(description="Repeatable GTK vs GPU visual & interaction parity harness")
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--states", default=None, help="Comma-separated state slugs")
    scope.add_argument("--group", choices=STATE_GROUPS, help="Capture an entire element group")
    parser.add_argument("--themes", default=None, help="Comma-separated themes (light,dark)")
    parser.add_argument("--hosts", default=None, help="Comma-separated hosts (gtk,gpu)")
    parser.add_argument("--size", default=DEFAULT_SIZE, help="Logical window size WIDTHxHEIGHT")
    parser.add_argument("--scale", type=int, default=DEFAULT_SCALE, help="Display scale 1..4")
    parser.add_argument("--motion", choices=("reduced", "normal"), default=None, help="Motion preference (default reduced)")
    parser.add_argument("--fixture", default=str(DEFAULT_FIXTURE) if DEFAULT_FIXTURE.is_file() else "none")
    parser.add_argument("--out", type=Path, help="Output directory for captures, pairs, and reports")
    parser.add_argument("--compare-only", type=Path, help="Run offline analysis on an existing capture directory")
    parser.add_argument("--run-id", default=None, help="Expected or explicit parity run identifier")
    parser.add_argument("--channel-tolerance", type=int, default=2, help="Per-channel tolerance 0..255")
    parser.add_argument("--gtk-exe", type=Path, help="Prebuilt layer-linux parity_capture test executable")
    parser.add_argument("--gpu-exe", type=Path, help="Prebuilt layer-linux-gpu parity_capture test executable")
    parser.add_argument("--gpu-lock", type=Path, default=DEFAULT_GPU_LOCK, help="Exclusive lock file for GPU runs")
    parser.add_argument("--no-lock", action="store_true", help="Skip acquiring the GPU lock file")
    parser.add_argument("--timeout-ms", type=int, default=600000, help="Per-host capture timeout in milliseconds")
    parser.add_argument("--list-states", action="store_true", help="Print registered named states as JSON")
    return parser


def main(argv=None):
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if args.list_states:
        payload = {
            "default_states": list(DEFAULT_STATES),
            "groups": STATE_GROUPS,
            "states": [asdict(STATE_SPECS[name]) for name in STATE_SPECS],
        }
        print(json.dumps(payload, indent=2))
        return 0

    if not 0 <= args.channel_tolerance <= 255:
        parser.error("--channel-tolerance must be in 0..255")

    try:
        if args.compare_only is not None:
            capture_dir = args.compare_only.resolve()
            out_dir = None if args.out is None else args.out.resolve()
            selected_themes = resolve_themes(args.themes) if args.themes is not None else None
            selected_hosts = resolve_hosts(args.hosts) if args.hosts is not None else None
            selected_scope = STATE_GROUPS[args.group] if args.group else args.states
            selected_states = [s.name for s in resolve_states(selected_scope)] if selected_scope is not None else None
            report = compare_directory(
                capture_dir,
                out_dir=out_dir,
                themes=selected_themes,
                states=selected_states,
                hosts=selected_hosts,
                run_id=args.run_id,
                expected_reduced_motion=None if args.motion is None else args.motion == "reduced",
                channel_tolerance=args.channel_tolerance,
            )
            print(json.dumps(report["summary"], indent=2))
            return 0 if report["acquisition"]["complete"] else 1

        if args.out is None:
            parser.error("--out is required unless --compare-only or --list-states is used")
        out_dir = validate_output_dir(args.out, live_capture=True)
        width, height = parse_size(args.size)
        scale = validate_scale(args.scale)
        themes = resolve_themes(DEFAULT_THEMES if args.themes is None else args.themes)
        selected_scope = STATE_GROUPS[args.group] if args.group else args.states
        states = resolve_states(DEFAULT_STATES if selected_scope is None else selected_scope)
        hosts = resolve_hosts(DEFAULT_HOSTS if args.hosts is None else args.hosts)
        fixture = None if args.fixture in ("", "none") else Path(args.fixture).expanduser().resolve(strict=True)
        run_id = args.run_id or generate_run_id()
        if not re.fullmatch(r"[A-Za-z0-9_.-]+", run_id):
            parser.error("--run-id must contain only letters, digits, periods, underscores or hyphens")
        reduced_motion = args.motion != "normal"

        out_dir.mkdir(parents=True, exist_ok=True)
        (out_dir / "session").mkdir(parents=True, exist_ok=True)
        run_manifest = {
            "run_id": run_id,
            "hosts": hosts,
            "themes": themes,
            "states": [s.name for s in states],
            "size": [width, height],
            "scale": scale,
            "fixture": str(fixture) if fixture else "none",
            "reduced_motion": reduced_motion,
            "utc_offset_minutes": int(datetime.datetime.now().astimezone().utcoffset().total_seconds() / 60),
        }
        (out_dir / "run.json").write_text(json.dumps(run_manifest, indent=2) + "\n")

        executables = {}
        for host in hosts:
            override = args.gtk_exe if host == "gtk" else args.gpu_exe
            if override is not None:
                executables[host] = override.resolve(strict=True)
            else:
                executables[host] = build_test_executable(
                    host,
                    root=ROOT,
                    log_path=out_dir / "session" / f"build-{host}.log",
                )

        for host in hosts:
            for theme in themes:
                run_host_capture(
                    host=host,
                    theme=theme,
                    width=width,
                    height=height,
                    scale=scale,
                    states=states,
                    fixture=fixture,
                    out_dir=out_dir,
                    executable=executables[host],
                    root=ROOT,
                    gpu_lock=args.gpu_lock,
                    use_lock=not args.no_lock,
                    timeout_ms=args.timeout_ms,
                    run_id=run_id,
                    reduced_motion=reduced_motion,
                )

        report = compare_directory(
            out_dir,
            out_dir=out_dir,
            themes=themes,
            states=[s.name for s in states],
            hosts=hosts,
            run_id=run_id,
            expected_size=[width, height],
            expected_scale=scale,
            expected_fixture=str(fixture) if fixture else "none",
            expected_reduced_motion=reduced_motion,
            channel_tolerance=args.channel_tolerance,
        )
        print(json.dumps(report["summary"], indent=2))
        return 0 if report["acquisition"]["complete"] else 1
    except (ValueError, OSError, RuntimeError) as err:
        parser.exit(1, f"{err}\n")


if __name__ == "__main__":
    raise SystemExit(main())

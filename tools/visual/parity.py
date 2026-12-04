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
import numpy as np
from PIL import Image, ImageChops, ImageDraw

from parity_a11y import center_of, normalize_role, rect_contains_point, select_node, valid_bounds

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
            fallback_target="active-layer-row",
            expected_cursor="default",
            compare_against_default=True,
        ),
        StateSpec(
            name="pressed",
            description="Primary pointer button pressed on Layers blend selector",
            panel="Layers",
            action="press",
            target_query="layer-blend",
            fallback_target="active-layer-row",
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
            fallback_target="active-layer-row",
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


def gtk_settings_ini(theme):
    prefer_dark = 1 if theme == "dark" else 0
    lines = [
        "[Settings]",
        "gtk-theme-name=Adwaita",
        f"gtk-application-prefer-dark-theme={prefer_dark}",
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
        "gtk-enable-animations=0",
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


def prepare_session_files(session_dir, theme):
    session_dir = Path(session_dir)
    for subdir in ("config/gtk-4.0", "cache", "state", "data", "tmp", "nvidia", "fontconfig"):
        (session_dir / subdir).mkdir(parents=True, exist_ok=True)
    ini_path = session_dir / "config" / "gtk-4.0" / "settings.ini"
    ini_path.write_text(gtk_settings_ini(theme))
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
    gtk_bin=None,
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
            "CAPY_PARITY_FIXTURE": str(fixture) if fixture else "none",
            "CAPY_PARITY_A11Y_HELPER": str(a11y_helper),
            "CAPY_PARITY_REDUCED_MOTION": "1",
        }
    )
    if gtk_bin is not None:
        env["CAPY_PARITY_GTK_BIN"] = str(gtk_bin)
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
            if exe not in ("dbus-broker", "dbus-broker-launch"):
                continue
            if exe == "dbus-broker-launch" and not any(b"accessibility.conf" in arg for arg in cmdline):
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
):
    capture_dir = Path(out_dir) / host / theme
    capture_dir.mkdir(parents=True, exist_ok=True)
    session_dir = Path(out_dir) / "session" / f"{host}-{theme}"
    prepare_session_files(session_dir, theme)
    runtime_tmp = session_dir / "tmp"
    ephemeral_tmp = None
    if len(str(runtime_tmp)) > 44 and Path("/mnt/localssd").is_dir():
        slug = f"p-{os.getpid()}-{host[0]}{theme[0]}"
        ephemeral_tmp = Path("/mnt/localssd") / slug
        ephemeral_tmp.mkdir(parents=True, exist_ok=True)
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


def sample_rect_probes(image, rect, scale=1.0):
    if not valid_bounds(rect):
        return None
    x, y, w, h = [float(v) * float(scale) for v in rect]
    points = {
        "center": (x + w * 0.5, y + h * 0.5),
        "edge_left": (x + min(3.0 * scale, w * 0.25), y + h * 0.5),
        "edge_top": (x + w * 0.5, y + min(3.0 * scale, h * 0.25)),
    }
    samples = {}
    for key, (px, py) in points.items():
        sample = sample_point_median(image, px, py, radius=1)
        if sample is not None:
            samples[key] = sample
    return samples or None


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
            "delta_e": None,
        }
    g_rgb = gtk_sample["rgb"]
    b_rgb = gpu_sample["rgb"]
    return {
        "gtk": gtk_sample,
        "gpu": gpu_sample,
        "delta_rgb": [b_rgb[0] - g_rgb[0], b_rgb[1] - g_rgb[1], b_rgb[2] - g_rgb[2]],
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
        return "unknown"
    cleaned = value.strip().lower()
    if cleaned in KNOWN_CURSOR_NAMES:
        return cleaned
    return "unknown"


def extract_cursor(meta=None, inventory=None):
    if isinstance(meta, dict):
        direct = normalize_cursor(meta.get("cursor"))
        if direct != "unknown":
            return direct
    if isinstance(inventory, dict):
        direct = normalize_cursor(inventory.get("cursor"))
        if direct != "unknown":
            return direct
        for entry in inventory.get("picked_ancestry") or []:
            if isinstance(entry, dict):
                candidate = normalize_cursor(entry.get("cursor"))
                if candidate != "unknown":
                    return candidate
    return "unknown"


def compare_cursors(gtk_cursor, gpu_cursor):
    g = normalize_cursor(gtk_cursor)
    b = normalize_cursor(gpu_cursor)
    matched = None if ("unknown" in (g, b)) else (g == b)
    return {"gtk": g, "gpu": b, "matched": matched}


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
    nodes = (a11y_doc or {}).get("nodes") or []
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


def match_a11y_nodes(gtk_a11y, gpu_a11y, gtk_panel_rect=None, gpu_panel_rect=None):
    gtk_nodes = extract_actionable_nodes(gtk_a11y)
    gpu_nodes = extract_actionable_nodes(gpu_a11y)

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
            ambiguous.append(
                {
                    "key": list(key),
                    "gtk_count": len(g_list),
                    "gpu_count": len(b_list),
                    "gtk_bounds": [n["bounds"] for n in g_list],
                    "gpu_bounds": [n["bounds"] for n in b_list],
                }
            )

    matched.sort(key=lambda row: (-row["delta"]["max_abs"], row["name"].casefold()))
    max_delta = max((row["delta"]["max_abs"] for row in matched), default=0.0)
    layers_matched = [row for row in matched if row["in_layers"]]
    layers_missing = [row for row in missing_on_gpu if row["in_layers"]]
    layers_extra = [row for row in extra_on_gpu if row["in_layers"]]

    return {
        "gtk_actionable_count": len(gtk_nodes),
        "gpu_actionable_count": len(gpu_nodes),
        "matched_count": len(matched),
        "missing_on_gpu_count": len(missing_on_gpu),
        "extra_on_gpu_count": len(extra_on_gpu),
        "ambiguous_count": len(ambiguous),
        "max_abs_delta": max_delta,
        "layers_scope": {
            "matched_count": len(layers_matched),
            "missing_on_gpu_count": len(layers_missing),
            "extra_on_gpu_count": len(layers_extra),
            "max_abs_delta": max((row["delta"]["max_abs"] for row in layers_matched), default=0.0),
        },
        "matched": matched,
        "missing_on_gpu": missing_on_gpu,
        "extra_on_gpu": extra_on_gpu,
        "ambiguous": ambiguous,
    }


def extract_text_entries(a11y_doc, inventory_doc=None):
    entries = collections.defaultdict(list)
    for node in (a11y_doc or {}).get("nodes") or []:
        bounds = node.get("text_bounds") if valid_bounds(node.get("text_bounds")) else node.get("window_bounds")
        if not valid_bounds(bounds):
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
        norm = [round(float(v), 2) for v in bounds]
        source = "a11y_text_bounds" if valid_bounds(node.get("text_bounds")) else "a11y_window_bounds"
        if not any(existing["bounds"] == norm for existing in entries[text]):
            entries[text].append({"text": text, "bounds": norm, "source": source, "role": role})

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
            entries[text].insert(
                0,
                {
                    "text": text,
                    "bounds": norm,
                    "layout_px": list(layout) if isinstance(layout, (list, tuple)) and len(layout) == 2 else None,
                    "font": widget.get("font"),
                    "source": "gtk_label_inventory",
                    "role": "label",
                },
            )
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
                    entries[text].insert(
                        0,
                        {
                            "text": text,
                            "bounds": norm,
                            "panel": panel_name,
                            "source": "gpu_text_run",
                            "role": "label",
                        },
                    )
    return entries


def _center_distance(a, b):
    ca = center_of(a)
    cb = center_of(b)
    return math.hypot(ca[0] - cb[0], ca[1] - cb[1])


def match_text_extents(gtk_a11y, gpu_a11y, gtk_inv=None, gpu_inv=None, gtk_panel_rect=None, gpu_panel_rect=None):
    gtk_entries = extract_text_entries(gtk_a11y, gtk_inv)
    gpu_entries = extract_text_entries(gpu_a11y, gpu_inv)
    matched = []
    for text in sorted(set(gtk_entries) & set(gpu_entries)):
        g_list = gtk_entries[text]
        b_list = gpu_entries[text]
        best_pair = None
        for g_item in g_list:
            g_in_layers = _in_rect(g_item["bounds"], gtk_panel_rect)
            for b_item in b_list:
                b_in_layers = _in_rect(b_item["bounds"], gpu_panel_rect)
                both_in_layers = g_in_layers and b_in_layers
                same_panel_band = g_in_layers == b_in_layers
                dist = _center_distance(g_item["bounds"], b_item["bounds"])
                rank = (0 if both_in_layers else (1 if same_panel_band else 2), dist)
                if best_pair is None or rank < best_pair[0]:
                    best_pair = (rank, g_item, b_item, both_in_layers)
        _, g_item, b_item, both_in_layers = best_pair
        matched.append(
            {
                "text": text,
                "gtk_bounds": g_item["bounds"],
                "gpu_bounds": b_item["bounds"],
                "gtk_source": g_item["source"],
                "gpu_source": b_item["source"],
                "gtk_layout_px": g_item.get("layout_px"),
                "gtk_font": g_item.get("font"),
                "delta": _rect_delta(g_item["bounds"], b_item["bounds"]),
                "in_layers": both_in_layers,
            }
        )
    matched.sort(key=lambda row: (not row["in_layers"], -row["delta"]["max_abs"], row["text"]))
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


def find_target_bounds(state_spec, a11y_doc=None, meta=None):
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
):
    roles = {}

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

    gtk_ctrl_probes = sample_rect_probes(gtk_img, gtk_target_rect, scale)
    gpu_ctrl_probes = sample_rect_probes(gpu_img, gpu_target_rect, scale)
    roles["active_control_fill"] = compare_color_samples(
        (gtk_ctrl_probes or {}).get("edge_left") or (gtk_ctrl_probes or {}).get("center"),
        (gpu_ctrl_probes or {}).get("edge_left") or (gpu_ctrl_probes or {}).get("center"),
    )

    if state_spec.compare_against_default and baseline_gtk_img is not None and baseline_gpu_img is not None:
        gtk_base = sample_rect_probes(baseline_gtk_img, gtk_target_rect, scale)
        gpu_base = sample_rect_probes(baseline_gpu_img, gpu_target_rect, scale)
        gtk_shift = compute_shift_delta(
            (gtk_base or {}).get("edge_left") or (gtk_base or {}).get("center"),
            (gtk_ctrl_probes or {}).get("edge_left") or (gtk_ctrl_probes or {}).get("center"),
        )
        gpu_shift = compute_shift_delta(
            (gpu_base or {}).get("edge_left") or (gpu_base or {}).get("center"),
            (gpu_ctrl_probes or {}).get("edge_left") or (gpu_ctrl_probes or {}).get("center"),
        )
        shift_diff = None
        if gtk_shift is not None and gpu_shift is not None:
            shift_diff = [b - a for a, b in zip(gtk_shift["delta_rgb"], gpu_shift["delta_rgb"])]
        roles["state_overlay_shift"] = {
            "gtk_shift": gtk_shift,
            "gpu_shift": gpu_shift,
            "shift_delta_rgb": shift_diff,
        }

    if state_spec.popup_region:
        gtk_popup = select_node((gtk_a11y or {}).get("nodes") or [], state_spec.popup_region)
        gpu_popup = select_node((gpu_a11y or {}).get("nodes") or [], state_spec.popup_region)
        gtk_p_rect = gtk_popup.get("bounds") if gtk_popup.get("found") else None
        gpu_p_rect = gpu_popup.get("bounds") if gpu_popup.get("found") else None
        gtk_p_probes = sample_rect_probes(gtk_img, gtk_p_rect, scale)
        gpu_p_probes = sample_rect_probes(gpu_img, gpu_p_rect, scale)
        roles["popup_surface"] = compare_color_samples(
            (gtk_p_probes or {}).get("edge_left"),
            (gpu_p_probes or {}).get("edge_left"),
        )

    if state_spec.input_region:
        gtk_inp = select_node((gtk_a11y or {}).get("nodes") or [], state_spec.input_region)
        gpu_inp = select_node((gpu_a11y or {}).get("nodes") or [], state_spec.input_region)
        gtk_i_rect = gtk_inp.get("bounds") if gtk_inp.get("found") else None
        gpu_i_rect = gpu_inp.get("bounds") if gpu_inp.get("found") else None
        gtk_i_probes = sample_rect_probes(gtk_img, gtk_i_rect, scale)
        gpu_i_probes = sample_rect_probes(gpu_img, gpu_i_rect, scale)
        roles["rename_input_fill"] = compare_color_samples(
            (gtk_i_probes or {}).get("edge_left"),
            (gpu_i_probes or {}).get("edge_left"),
        )

    return roles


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
        try:
            row = json.loads(line)
        except ValueError:
            continue
        state = row.get("state")
        if state:
            rows[state] = row
    return rows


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
        for png_path in sorted(theme_dir.glob("*.png")):
            state = png_path.stem
            if not STATE_SLUG_RE.fullmatch(state):
                continue
            meta = _read_json(theme_dir / f"{state}.meta.json") or manifest_rows.get(state) or {}
            if meta.get("status") not in (None, "captured"):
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
    lines = [
        "# GTK vs GPU Parity Report",
        "",
        f"- Generated: `{report['generated_at']}`",
        f"- Capture root: `{report['capture_dir']}`",
        f"- Channel tolerance: `{report['channel_tolerance']}`",
        f"- Pairs analyzed: `{len(report['pairs'])}`",
        "",
        "## Summary",
        "",
        "| Theme | State | Exact Diff % | Tol Diff % | RMSE | Layers Crop Diff % | Matched A11y | Missing GPU | Max Bounds Δ | Cursor (GTK / GPU) | Sheet |",
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |",
    ]

    for pair in report["pairs"]:
        img = pair["image_diff"]
        exact_pct = f"{img['exact_diff_pct']:.2f}%" if img["exact_diff_pct"] is not None else "size mismatch"
        tol_pct = f"{img['tolerated_diff_pct']:.2f}%" if img["tolerated_diff_pct"] is not None else "—"
        rmse = f"{img['rmse']:.2f}" if img["rmse"] is not None else "—"
        layers_crop = pair.get("layers_crop")
        crop_pct = (
            f"{layers_crop['overlap_diff']['tolerated_diff_pct']:.2f}%"
            if layers_crop and layers_crop["overlap_diff"]["tolerated_diff_pct"] is not None
            else "—"
        )
        a11y = pair["a11y"]
        cursor = pair["cursor"]
        cur_str = f"{cursor['gtk']} / {cursor['gpu']}"
        rel_pair = Path(pair["pair_png"]).name
        lines.append(
            f"| {pair['theme']} | `{pair['state']}` | {exact_pct} | {tol_pct} | {rmse} | {crop_pct} | "
            f"{a11y['matched_count']} | {a11y['missing_on_gpu_count']} | {a11y['max_abs_delta']:.2f} | "
            f"`{cur_str}` | `{rel_pair}` |"
        )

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
        lines.append(f"- Cursor: GTK `{cursor['gtk']}` vs GPU `{cursor['gpu']}` (matched: `{cursor['matched']}`)")
        if pair.get("layers_crop"):
            lc = pair["layers_crop"]
            rd = lc["rect_delta"]
            lines.append(
                f"- Layers panel bounds: GTK `{lc['gtk_rect']}` vs GPU `{lc['gpu_rect']}` "
                f"(dx={rd['dx']}, dy={rd['dy']}, dw={rd['dw']}, dh={rd['dh']})"
            )

        roles = pair.get("role_colors") or {}
        if roles:
            lines.extend(["", "### Role Colors", "", "| Role | GTK | GPU | ΔRGB | ΔE |", "| --- | --- | --- | --- | ---: |"])
            for role_name, entry in roles.items():
                if role_name == "state_overlay_shift":
                    g_sh = entry.get("gtk_shift")
                    b_sh = entry.get("gpu_shift")
                    g_txt = str(g_sh["delta_rgb"]) if g_sh else "—"
                    b_txt = str(b_sh["delta_rgb"]) if b_sh else "—"
                    diff_txt = str(entry.get("shift_delta_rgb")) if entry.get("shift_delta_rgb") is not None else "—"
                    lines.append(f"| `{role_name}` | `{g_txt}` | `{b_txt}` | `{diff_txt}` | — |")
                    continue
                g_hex = entry["gtk"]["hex"] if entry.get("gtk") else "—"
                b_hex = entry["gpu"]["hex"] if entry.get("gpu") else "—"
                d_rgb = str(entry["delta_rgb"]) if entry.get("delta_rgb") is not None else "—"
                d_e = f"{entry['delta_e']:.2f}" if entry.get("delta_e") is not None else "—"
                lines.append(f"| `{role_name}` | `{g_hex}` | `{b_hex}` | `{d_rgb}` | {d_e} |")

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
        if missing:
            names = ", ".join(f"`{m['name']}` ({m['role']})" for m in missing[:15])
            lines.extend(["", f"- Missing actionable nodes on GPU ({len(missing)}): {names}"])
        if extra:
            names = ", ".join(f"`{m['name']}` ({m['role']})" for m in extra[:15])
            lines.extend(["", f"- Extra actionable nodes on GPU ({len(extra)}): {names}"])

        text_extents = pair.get("text_extents") or []
        if text_extents:
            lines.extend(
                [
                    "",
                    "### Matched Text Extents",
                    "",
                    "| Text | GTK Bounds | GPU Bounds | dx | dy | dw | dh |",
                    "| --- | --- | --- | ---: | ---: | ---: | ---: |",
                ]
            )
            for row in text_extents[:15]:
                d = row["delta"]
                lines.append(
                    f"| {row['text']} | `{row['gtk_bounds']}` | `{row['gpu_bounds']}` | "
                    f"{d['dx']:.2f} | {d['dy']:.2f} | {d['dw']:.2f} | {d['dh']:.2f} |"
                )

    return "\n".join(lines) + "\n"


def compare_directory(capture_dir, out_dir=None, themes=None, states=None, channel_tolerance=2):
    capture_dir = Path(capture_dir).resolve()
    out_dir = capture_dir if out_dir is None else Path(out_dir).resolve()
    pairs_dir = out_dir / "pairs"
    crops_dir = pairs_dir / "crops"
    pairs_dir.mkdir(parents=True, exist_ok=True)
    crops_dir.mkdir(parents=True, exist_ok=True)

    gtk_caps = discover_host_captures(capture_dir, "gtk")
    gpu_caps = discover_host_captures(capture_dir, "gpu")

    allowed_themes = set(themes) if themes else None
    allowed_states = set(states) if states else None

    def keep(key):
        theme, state = key
        if allowed_themes and theme not in allowed_themes:
            return False
        if allowed_states and state not in allowed_states:
            return False
        return True

    gtk_keys = {k for k in gtk_caps if keep(k)}
    gpu_keys = {k for k in gpu_caps if keep(k)}
    common_keys = sorted(gtk_keys & gpu_keys, key=lambda k: (k[0], DEFAULT_STATES.index(k[1]) if k[1] in DEFAULT_STATES else 999, k[1]))

    baseline_images = {}
    for theme in VALID_THEMES:
        if (theme, "default") in gtk_caps and (theme, "default") in gpu_caps:
            baseline_images[theme] = (
                Image.open(gtk_caps[(theme, "default")]["png"]).convert("RGB"),
                Image.open(gpu_caps[(theme, "default")]["png"]).convert("RGB"),
            )

    pair_reports = []
    for theme, state in common_keys:
        g_cap = gtk_caps[(theme, state)]
        b_cap = gpu_caps[(theme, state)]
        state_spec = STATE_SPECS.get(
            state,
            StateSpec(name=state, description=state, panel="Layers", action="custom", target_query="layers-panel"),
        )
        g_img = Image.open(g_cap["png"]).convert("RGB")
        b_img = Image.open(b_cap["png"]).convert("RGB")
        scale = float(g_cap["meta"].get("scale") or b_cap["meta"].get("scale") or 1.0)

        pair_png = pairs_dir / f"{theme}-{state}.png"
        diff_png = pairs_dir / f"{theme}-{state}-diff.png"
        equal_size = save_pair_sheet(g_img, b_img, pair_png, diff_png, label=f"{theme}/{state}")
        img_diff = compute_image_diff(g_img, b_img, channel_tolerance=channel_tolerance)

        gtk_panel_rect = find_panel_bounds(state_spec.panel, g_cap["a11y"], g_cap["inventory"], g_cap["meta"])
        gpu_panel_rect = find_panel_bounds(state_spec.panel, b_cap["a11y"], b_cap["inventory"], b_cap["meta"])
        gtk_target_rect = find_target_bounds(state_spec, g_cap["a11y"], g_cap["meta"])
        gpu_target_rect = find_target_bounds(state_spec, b_cap["a11y"], b_cap["meta"])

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
        active_crop = None
        if gtk_target_rect and gpu_target_rect and gtk_target_rect != gtk_panel_rect:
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

        a11y_report = match_a11y_nodes(g_cap["a11y"], b_cap["a11y"], gtk_panel_rect, gpu_panel_rect)
        text_matches = match_text_extents(
            g_cap["a11y"],
            b_cap["a11y"],
            g_cap["inventory"],
            b_cap["inventory"],
            gtk_panel_rect,
            gpu_panel_rect,
        )
        base_g, base_b = baseline_images.get(theme, (None, None))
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
        )
        cursor_report = compare_cursors(
            extract_cursor(g_cap["meta"], g_cap["inventory"]),
            extract_cursor(b_cap["meta"], b_cap["inventory"]),
        )

        pair_reports.append(
            {
                "theme": theme,
                "state": state,
                "scale": scale,
                "gtk_png": str(g_cap["png"]),
                "gpu_png": str(b_cap["png"]),
                "pair_png": str(pair_png),
                "diff_png": str(diff_png) if equal_size else None,
                "image_diff": img_diff,
                "layers_crop": layers_crop,
                "active_crop": active_crop,
                "a11y": a11y_report,
                "text_extents": text_matches,
                "role_colors": role_colors,
                "cursor": cursor_report,
            }
        )

    report = {
        "generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "capture_dir": str(capture_dir),
        "out_dir": str(out_dir),
        "channel_tolerance": channel_tolerance,
        "summary": {
            "pair_count": len(pair_reports),
            "gtk_only_count": len(gtk_keys - gpu_keys),
            "gpu_only_count": len(gpu_keys - gtk_keys),
            "max_rmse": max(
                (p["image_diff"]["rmse"] for p in pair_reports if p["image_diff"]["rmse"] is not None),
                default=None,
            ),
            "max_bounds_delta": max((p["a11y"]["max_abs_delta"] for p in pair_reports), default=0.0),
        },
        "unpaired": {
            "gtk_only": [list(k) for k in sorted(gtk_keys - gpu_keys)],
            "gpu_only": [list(k) for k in sorted(gpu_keys - gtk_keys)],
        },
        "pairs": pair_reports,
    }

    (out_dir / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    (out_dir / "report.md").write_text(render_markdown_report(report))
    return report


def build_arg_parser():
    parser = argparse.ArgumentParser(description="Repeatable GTK vs GPU visual & interaction parity harness")
    parser.add_argument("--states", default=None, help="Comma-separated state slugs")
    parser.add_argument("--themes", default=",".join(DEFAULT_THEMES), help="Comma-separated themes (light,dark)")
    parser.add_argument("--hosts", default=",".join(DEFAULT_HOSTS), help="Comma-separated hosts (gtk,gpu)")
    parser.add_argument("--size", default=DEFAULT_SIZE, help="Logical window size WIDTHxHEIGHT")
    parser.add_argument("--scale", type=int, default=DEFAULT_SCALE, help="Display scale 1..4")
    parser.add_argument("--fixture", default=str(DEFAULT_FIXTURE) if DEFAULT_FIXTURE.is_file() else "none")
    parser.add_argument("--out", type=Path, help="Output directory for captures, pairs, and reports")
    parser.add_argument("--compare-only", type=Path, help="Run offline analysis on an existing capture directory")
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
            "states": [asdict(STATE_SPECS[name]) for name in STATE_SPECS],
        }
        print(json.dumps(payload, indent=2))
        return 0

    if not 0 <= args.channel_tolerance <= 255:
        parser.error("--channel-tolerance must be in 0..255")

    try:
        themes = resolve_themes(args.themes)
        if args.compare_only is not None:
            capture_dir = args.compare_only.resolve()
            out_dir = capture_dir if args.out is None else args.out.resolve()
            selected_states = _split_csv(args.states) if args.states is not None else None
            report = compare_directory(
                capture_dir,
                out_dir=out_dir,
                themes=themes,
                states=selected_states,
                channel_tolerance=args.channel_tolerance,
            )
            print(json.dumps(report["summary"], indent=2))
            return 0

        if args.out is None:
            parser.error("--out is required unless --compare-only or --list-states is used")
        out_dir = validate_output_dir(args.out, live_capture=True)
        width, height = parse_size(args.size)
        scale = validate_scale(args.scale)
        states = resolve_states(DEFAULT_STATES if args.states is None else args.states)
        hosts = resolve_hosts(args.hosts)
        fixture = None if args.fixture in ("", "none") else Path(args.fixture).expanduser().resolve(strict=True)

        out_dir.mkdir(parents=True, exist_ok=True)
        (out_dir / "session").mkdir(parents=True, exist_ok=True)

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
                )

        report = compare_directory(
            out_dir,
            out_dir=out_dir,
            themes=themes,
            states=[s.name for s in states],
            channel_tolerance=args.channel_tolerance,
        )
        print(json.dumps(report["summary"], indent=2))
        return 0
    except (ValueError, OSError, RuntimeError) as err:
        parser.exit(1, f"{err}\n")


if __name__ == "__main__":
    raise SystemExit(main())

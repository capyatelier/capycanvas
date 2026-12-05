"""Native dock geometry on fresh windows and during one continuous corner drag."""

import itertools
import json
import math
from pathlib import Path
import re

from PIL import Image

SIZES = [(1024, 700), (1440, 900), (1920, 1080), (2560, 1440)]
BREAKPOINT = [(1599, 900), (1600, 900)]


def size_name(size):
    return f"{size[0]}x{size[1]}"


def plans(scale, mode, cold_size=None):
    sizes = SIZES if scale == 1 else SIZES[:3]

    def step(phase, size):
        return {"name": f"{phase}-{size_name(size)}", "size": list(size)}

    if mode in ("all", "cold"):
        for size in ([cold_size] if cold_size else sizes):
            yield {
                "name": "cold-" + size_name(size),
                "initial": list(size),
                "monitor": list(size),
                "steps": [step("cold", size)],
            }
    if mode in ("all", "live"):
        ordered = sizes[:2] + BREAKPOINT + sizes[2:]
        peak = ordered[-1]
        yield {
            "name": "live",
            "initial": [peak[0] + 64, peak[1] + 48],
            "monitor": [peak[0] + 128, peak[1] + 96],
            "steps": [
                step("start", sizes[0]),
                *(step("up", s) for s in ordered[1:]),
                *(step("down", s) for s in reversed(ordered[:-1])),
            ],
        }


def cell_dir(root, host, theme, workspace, scale, plan):
    return root / host / theme / workspace / f"{scale}x" / plan["name"]


def valid_rect(value):
    return (
        isinstance(value, list)
        and len(value) == 4
        and all(isinstance(n, (int, float)) and math.isfinite(n) for n in value)
        and min(value[2:]) > 0
    )


def read_cell(directory, step, plan, scale, expected, workspace_id):
    raw = json.loads((directory / "resize.json").read_text())
    if (
        any(raw.get(key) != value for key, value in expected.items())
        or not isinstance(raw.get("pid"), int)
        or raw["pid"] <= 0
    ):
        raise ValueError("native arm identity mismatch")
    index = plan["steps"].index(step)
    samples = raw.get("samples", [])
    if [s.get("step") for s in samples] != plan["steps"][: len(samples)] or index >= len(samples):
        raise ValueError("missing or misordered native resize step")
    if index == len(plan["steps"]) - 1 and raw.get("complete") is not True:
        raise ValueError("native resize did not complete or confirm the final window origin")
    sample = samples[index]
    observed = sample["observed"]
    if observed.get("viewport") != step["size"] or observed.get("workspace_id") != workspace_id:
        raise ValueError("presented window size or workspace differs from request")
    if observed.get("scale") != scale or not observed.get("panels"):
        raise ValueError("native scale or mounted panels differ from request")
    if not valid_rect(observed.get("work_area")) or any(
        not isinstance(observed.get(key), dict)
        or any(not valid_rect(value) for value in observed[key].values())
        for key in ("panels", "tabs", "rails")
    ):
        raise ValueError("invalid mounted geometry")
    name = step["name"]
    source = directory / f"{name}.png"
    frame = json.loads((directory / f"{name}.json").read_text())
    x, y = (round(v * scale) for v in sample["origin"])
    width, height = (round(v * scale) for v in step["size"])
    with Image.open(source) as image:
        if list(image.size) != frame.get("dimensions") or list(image.size) != [
            v * scale for v in plan["monitor"]
        ]:
            raise ValueError("physical compositor capture extent differs from configured monitor")
        if x < 0 or y < 0 or x + width > image.width or y + height > image.height:
            raise ValueError("client rectangle extends outside compositor capture")
        image.load()
    return {
        "pid": raw["pid"],
        "geometry": observed,
        "monitor_png": str(source),
        "client_crop_px": [x, y, width, height],
        "monitor_px": frame["dimensions"],
    }


def differences(left, right):
    result = []
    for kind in ("work_area", "panels", "tabs", "rails"):
        first, second = left[kind], right[kind]
        if kind == "work_area":
            first, second = {"canvas": first}, {"canvas": second}
        for name in sorted(first.keys() | second.keys()):
            if first.get(name) != second.get(name):
                result.append(
                    {"kind": kind, "name": name, "first": first.get(name), "second": second.get(name)}
                )
    return result


def compare(root, manifest, workspace_ids):
    cells = []
    incomplete = list(manifest.get("errors", []))
    mismatches = []
    for theme, workspace, scale in itertools.product(
        manifest["themes"], manifest["workspaces"], manifest["scales"]
    ):
        by_size = {}
        for plan in plans(scale, manifest["mode"], manifest.get("cold_size")):
            for step in plan["steps"]:
                cell_identity = {
                    "theme": theme,
                    "workspace": workspace,
                    "scale": scale,
                    "state": step["name"],
                    "size": step["size"],
                }
                hosts = {}
                for host in manifest["hosts"]:
                    directory = cell_dir(root, host, theme, workspace, scale, plan)
                    try:
                        hosts[host] = read_cell(
                            directory,
                            step,
                            plan,
                            scale,
                            {
                                "run_id": manifest["run_id"],
                                "host": host,
                                "theme": theme,
                                "workspace": workspace,
                            },
                            workspace_ids[workspace],
                        )
                    except (OSError, ValueError, KeyError, TypeError, IndexError) as err:
                        incomplete.append({**cell_identity, "host": host, "error": str(err)})
                cells.append({**cell_identity, "hosts": hosts})
                if "gtk" in hosts and "gpu" in hosts:
                    for change in differences(hosts["gtk"]["geometry"], hosts["gpu"]["geometry"]):
                        mismatches.append({**cell_identity, "comparison": "gtk/gpu", **change})
                for host, cell in hosts.items():
                    identity = (host, tuple(step["size"]))
                    previous = by_size.setdefault(identity, (step["name"], cell["geometry"]))
                    for change in differences(previous[1], cell["geometry"]):
                        mismatches.append(
                            {
                                **cell_identity,
                                "host": host,
                                "comparison": previous[0] + "/" + step["name"],
                                **change,
                            }
                        )
    paired = set(manifest["hosts"]) == {"gtk", "gpu"}
    status = "incomplete" if incomplete or not paired else "fail" if mismatches else "pass"
    return {
        "run_id": manifest["run_id"],
        "status": status,
        "paired": paired,
        "cells": cells,
        "incomplete": incomplete,
        "differences": mismatches,
    }


def acquire(args, parity, root, manifest_file):
    if manifest_file.exists() or any((root / h).exists() for h in parity.VALID_HOSTS):
        raise ValueError("window-size output already contains a native acquisition")
    if args.scale is not None and args.scale not in (1, 2):
        raise ValueError("window-size suite supports scales 1 and 2")
    if args.size and args.window_sizes != "cold":
        raise ValueError("--size selects a single fresh window with --window-sizes cold")
    if args.group or args.capture_sources or args.font_controls:
        raise ValueError("window-size suite takes its states from the resize journey")
    names = (args.states.split(",") if isinstance(args.states, str) else args.states) or [
        f"{s}-default" for s in parity.WORKSPACE_IDS
    ]
    workspaces = [s.removesuffix("-default") for s in names]
    if any(s not in parity.WORKSPACE_IDS or n != f"{s}-default" for s, n in zip(workspaces, names)):
        raise ValueError("--window-sizes --states accepts drawing workspace defaults")
    run_id = args.run_id or parity.generate_run_id()
    if not re.fullmatch(r"[A-Za-z0-9_.-]+", run_id):
        raise ValueError("invalid run ID")
    manifest = {
        "run_id": run_id,
        "mode": args.window_sizes,
        "workspaces": workspaces,
        "hosts": parity.resolve_hosts(args.hosts or parity.DEFAULT_HOSTS),
        "themes": parity.resolve_themes(args.themes or parity.DEFAULT_THEMES),
        "scales": [args.scale] if args.scale else [1, 2],
        "fixture": args.fixture,
        "errors": [],
        "cold_size": list(parity.parse_size(args.size)) if args.size else None,
    }
    root.mkdir(parents=True, exist_ok=True)
    manifest_file.write_text(json.dumps(manifest, indent=2) + "\n")
    fixture = None if args.fixture in ("", "none") else Path(args.fixture).resolve(strict=True)
    for host in manifest["hosts"]:
        exe = (args.gtk_exe if host == "gtk" else args.gpu_exe) or parity.build_test_executable(
            host, root=parity.ROOT
        )
        for theme, workspace, scale in itertools.product(
            manifest["themes"], workspaces, manifest["scales"]
        ):
            for plan in plans(scale, args.window_sizes, manifest["cold_size"]):
                dest = cell_dir(root, host, theme, workspace, scale, plan)
                dest.mkdir(parents=True)
                try:
                    parity._capture_arm(
                        host=host,
                        theme=theme,
                        width=plan["initial"][0],
                        height=plan["initial"][1],
                        scale=scale,
                        states=[parity.state_spec(workspace + "-default")],
                        fixture=fixture,
                        capture_dir=dest,
                        session_dir=dest / "session",
                        executable=Path(exe).resolve(),
                        root=parity.ROOT,
                        gpu_lock=args.gpu_lock,
                        use_lock=not args.no_lock,
                        timeout_ms=args.timeout_ms,
                        run_id=run_id,
                        reduced_motion=args.motion != "normal",
                        window_plan=plan,
                    )
                except (RuntimeError, OSError) as err:
                    manifest["errors"].append({"directory": str(dest), "error": str(err)})
                    manifest_file.write_text(json.dumps(manifest, indent=2) + "\n")
    return manifest


def run(args, parity):
    root = parity.validate_output_dir(args.compare_only or args.out, live_capture=not args.compare_only)
    manifest_file = root / "window-sizes-run.json"
    if args.compare_only:
        manifest = json.loads(manifest_file.read_text())
    else:
        manifest = acquire(args, parity, root, manifest_file)
    report = compare(root, manifest, parity.WORKSPACE_IDS)
    output = args.out if args.compare_only and args.out else root
    output.mkdir(parents=True, exist_ok=True)
    (output / "window-sizes-report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(
        f"Window sizes: {report['status']}; {len(report['cells'])} states, {len(report['differences'])} geometry differences, {len(report['incomplete'])} acquisition issues"
    )
    if args.capture_only:
        if len(manifest["hosts"]) != 1:
            raise ValueError("--capture-only requires a single --hosts value")
        return int(bool(report["incomplete"]))
    return {"pass": 0, "fail": 1, "incomplete": 2}[report["status"]]

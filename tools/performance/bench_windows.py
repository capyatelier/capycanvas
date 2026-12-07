#!/usr/bin/env python3
"""Run the Windows motion bench on a Windows PC over ssh and write the shared bench run layout.

Each pass starts one build with a fresh profile on a private desktop of the PC's logged-in account, injects pen
strokes, a wheel pan, a toolbar hover sweep and File menu opens into the app's own window, resizes it, and records
every present with PresentMon. The pass output becomes pass.json and frames.jsonl beside run.json under
~/capy-bench/runs/<run_id>/<device>/<version>/pass-<n>/, then the shared analyzer prints the comparison.

  python3 tools/performance/bench_windows.py run --device surfacepro --passes 3 \\
    --build before=/path/to/before-arm64 --build after=/path/to/after-arm64

A build directory holds the CapyCanvas.exe, capy-photo-reader.exe and dxcompiler.dll that
tools/windows-vm/build.ps1 writes. Name a commit with --build label=dir=sha. The PC needs PresentMon 2.x at
--presentmon (default %USERPROFILE%\\.local\\tools\\presentmon\\2.5.1\\PresentMon-2.5.1-x64.exe).
"""
import argparse
import csv
import datetime
import glob
import io
import json
import shutil
import subprocess
from collections import Counter
from pathlib import Path

from bench import pass_order
from bench_analyze import analyze_run, format_table

TOOLS = Path(__file__).resolve().parent
REPO = TOOLS.parents[1]
RUNS = Path.home() / "capy-bench/runs"
PCS = {"surfacepro": {"tier": "top", "refresh_hz": 120}, "p43s": {"tier": "low", "refresh_hz": 60}}
PRESENTMON = r"%USERPROFILE%\.local\tools\presentmon\2.5.1\PresentMon-2.5.1-x64.exe"
SCRIPTS = [("tools/windows-vm/test-desktop.ps1", "tools/windows-vm"), ("tools/windows-vm/TestDesktop.cs", "tools/windows-vm"),
           ("tools/windows-vm/CapyEnvironment.ps1", "tools/windows-vm"), ("tools/windows-vm/fixtures/CtkFixture.ps1", "tools/windows-vm/fixtures"),
           ("tools/performance/windows/CtkMotion.ps1", "tools/windows-vm/fixtures")]


def to_ns(ticks, freq):
    return ticks * 1_000_000_000 // freq


def number(text):
    try:
        return float(text)
    except (TypeError, ValueError):
        return None


def read_csv(text):
    return [row for row in csv.DictReader(io.StringIO(text.lstrip("﻿"))) if None not in row.values()]


def parse_presentmon(text, freq):
    rows = []
    for row in read_csv(text):
        if not (row.get("CPUStartQPC") or "").isdigit():
            continue
        start = to_ns(int(row["CPUStartQPC"]), freq)
        until = number(row.get("MsUntilDisplayed"))
        rows.append({"chain": row["SwapChainAddress"], "start_ns": start, "shown_ns": None if until is None else start + round(until * 1e6)})
    return rows


def window_ns(phase, freq):
    return {"begin_ns": to_ns(phase["begin_qpc"], freq), "end_ns": to_ns(phase["end_qpc"], freq)}


def busiest_chain(rows, window):
    chains = Counter(row["chain"] for row in rows if window["begin_ns"] <= row["start_ns"] <= window["end_ns"])
    return chains.most_common(1)[0][0] if chains else None


def frame_rows(rows, canvas, window):
    for row in rows:
        if row["shown_ns"] is None:
            continue
        surfaces = ["canvas", "window"] if row["chain"] == canvas else ["window"] if row["chain"] in window else ["popup"]
        yield from ({"surface": surface, "t_ns": row["shown_ns"]} for surface in surfaces)


def completions(directory):
    paths = {name: glob.glob(str(Path(directory) / f"latency-*-{name}.csv")) for name in ("input", "consumed", "frames")}
    if not all(paths.values()):
        return []
    read = lambda name: read_csv(Path(paths[name][0]).read_text())
    inputs = {int(row["sequence"]): int(row["sample_ns"]) for row in read("input")}
    frames = {int(row["frame"]): int(row["render_end_ns"]) for row in read("frames")}
    return [{"input_ns": inputs[int(row["sequence"])], "complete_ns": frames[int(row["frame"])]}
            for row in read("consumed") if int(row["sequence"]) in inputs and int(row["frame"]) in frames]


def menu_latencies(phases, rows, freq, window):
    records = []
    for menu in phases.get("menu", []):
        click, settled = to_ns(menu["click_qpc"], freq), to_ns(menu["settled_qpc"], freq)
        first = min((row["start_ns"] for row in rows if click <= row["start_ns"] <= settled and row["chain"] not in window), default=None)
        if first is not None:
            records.append({"input_ns": click, "ready_ns": first, "surface": "popup"})
    return records


def motion_step(step, phase, freq, surface=None, **extra):
    window = window_ns(phase, freq)
    return {"id": step, "status": "ok", **window, "motion": [window], **({"surface": surface} if surface else {}), **extra}


def steps_of(phases, rows, freq, directory, probe):
    launch = to_ns(phases["startup"]["launch_qpc"], freq)
    ready = int(probe["ready_qpc_ns"])
    steps = [{"id": "launch", "status": "ok", "begin_ns": launch, "end_ns": ready,
              "latency": [{"input_ns": launch, "ready_ns": ready, "evidence": "completed"}]}]
    pens = sorted(name for name in phases if name.startswith("pen") and name[3:].isdigit())
    done = completions(directory)
    if pens:
        windows = [window_ns(phases[name], freq) for name in pens]
        steps.append({"id": "draw.pen", "status": "ok", "begin_ns": windows[0]["begin_ns"], "end_ns": windows[-1]["end_ns"], "motion": windows,
                      "contacts": [{"down_ns": w["begin_ns"], "up_ns": w["end_ns"]} for w in windows], "completions": done})
    if "pan" in phases:
        steps.append(motion_step("nav.pan", phases["pan"], freq))
    if "hover" in phases:
        steps.append(motion_step("ui.hover", phases["hover"], freq, "window"))
    return steps


def pass_info(build, number_, device, steps, **extra):
    return {"schema": 1, "pass": number_, "cold": True, "host": "windows", "commit": build.get("commit"), "build": build["label"],
            "tier": device["tier"], "refresh_hz": device["refresh_hz"], "frames_evidence": "presented", "steps": steps, **extra}


def fail_pass(out, build, number_, device, reason):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    info = pass_info(build, number_, device, [{"id": "launch", "status": "error", "reason": reason}])
    (out / "pass.json").write_text(json.dumps(info, indent=1) + "\n")
    return info


def convert_pass(raw, out, build, number_, device):
    raw, out = Path(raw), Path(out)
    phases = json.loads((raw / "phases.json").read_text())
    if missing := [name for name in ("qpc_freq", "startup", "pen1", "hover") if name not in phases]:
        raise ValueError("the pass stopped before " + ", ".join(missing))
    freq = phases["qpc_freq"]
    rows = parse_presentmon((raw / "presentmon.csv").read_text(encoding="utf-8-sig"), freq)
    probe = json.loads(Path(glob.glob(str(raw / "presentation-probe-*.json"))[0]).read_text())
    canvas = busiest_chain(rows, window_ns(phases["pen1"], freq))
    window = {canvas, busiest_chain(rows, window_ns(phases["hover"], freq))}
    steps = steps_of(phases, rows, freq, raw, probe)
    menus = menu_latencies(phases, rows, freq, window)
    if menus:
        steps.append({"id": "ui.open", "status": "ok", "begin_ns": menus[0]["input_ns"], "end_ns": menus[-1]["ready_ns"], "surface": "popup", "latency": menus})
    steps.append({"id": "resize", "status": "ok", "extra": {"sizes": phases.get("resize", []), "injection_failures": phases.get("injection_failures")}})
    info = pass_info(build, number_, device, steps, adapter=probe["adapter"], present_mode=probe["present_mode"])
    out.mkdir(parents=True, exist_ok=True)
    (out / "pass.json").write_text(json.dumps(info, indent=1) + "\n")
    (out / "frames.jsonl").write_text("".join(json.dumps(row) + "\n" for row in frame_rows(rows, canvas, window)))
    return info


def ssh(host, command, check=True, **options):
    return subprocess.run(["ssh", "-o", "BatchMode=yes", host, command], check=check, capture_output=True, text=True, **options)


def scp(*arguments):
    subprocess.run(["scp", "-q", "-o", "BatchMode=yes", *arguments], check=True)


def remote_root(host):
    local_app_data = ssh(host, "echo %LOCALAPPDATA%").stdout.strip()
    return local_app_data + r"\CapyCanvasAgent\bench-windows"


def deploy(host, root, builds, presentmon):
    slash = root.replace("\\", "/")
    directories = ["tools", "runs", *(f"bin\\{label}" for label in builds), *sorted({"repo\\" + directory.replace("/", "\\") for _, directory in SCRIPTS})]
    ssh(host, " & ".join(f"mkdir {root}\\{directory} 2>nul" for directory in directories), check=False)
    for source, directory in SCRIPTS:
        scp(str(REPO / source), f"{host}:{slash}/repo/{directory}/")
    scp(str(TOOLS / "windows/Launch.ps1"), f"{host}:{slash}/")
    ssh(host, f'copy /y "{presentmon}" "{root}\\tools\\PresentMon.exe"')
    for label, record in builds.items():
        for path in Path(record["dir"]).iterdir():
            name = f"CapyBench-{label}.exe" if path.name == "CapyCanvas.exe" else path.name
            scp(str(path), f"{host}:{slash}/bin/{label}/{name}")


def run_pass(host, root, label, number_, output, strokes):
    remote = f"pass-{label}-{number_}"
    ssh(host, f"rmdir /s /q {root}\\runs\\{remote} 2>nul & del /q {root}\\runs\\{remote}.log 2>nul", check=False)
    result = ssh(host, f"powershell -NoProfile -ExecutionPolicy Bypass -File {root}\\Launch.ps1 -Root {root} "
                       f"-Executable {root}\\bin\\{label}\\CapyBench-{label}.exe -Label {remote} -Strokes {strokes}", check=False)
    raw = output / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    (raw / "launch.log").write_text(result.stdout + result.stderr)
    scp("-r", f"{host}:{root.replace(chr(92), '/')}/runs/{remote}/*", str(raw) + "/")
    shutil.rmtree(raw / "storage", ignore_errors=True)
    return result.stdout


def run(args):
    device = {**PCS.get(args.device, {"tier": "top", "refresh_hz": 60}), **{key: value for key, value in
              (("tier", args.tier), ("refresh_hz", args.refresh_hz)) if value}}
    builds = {}
    for spec in args.build:
        label, directory, *commit = spec.split("=")
        if not (Path(directory) / "CapyCanvas.exe").is_file():
            raise SystemExit(f"{directory} has no CapyCanvas.exe")
        builds[label] = {"label": label, "dir": directory, "commit": commit[0] if commit else None}
    root = remote_root(args.device)
    deploy(args.device, root, builds, args.presentmon)
    order = pass_order(list(builds), args.passes, quick=True)
    run_dir = RUNS / args.run_id
    report = {"schema": 1, "run_id": args.run_id, "host": "windows", "versions": list(builds), "devices": {args.device: device},
              "builds": {label: {key: value for key, value in record.items() if key != "dir"} for label, record in builds.items()},
              "order": order, "date": datetime.date.today().isoformat()}
    (run_dir / args.device).mkdir(parents=True, exist_ok=True)
    (run_dir / "run.json").write_text(json.dumps(report, indent=2) + "\n")
    for entry in order:
        label, number_ = entry["version"], entry["pass"]
        output = run_dir / args.device / label / f"pass-{number_}"
        shutil.rmtree(output, ignore_errors=True)
        print(f"{args.device} {label} pass {number_}", flush=True)
        print(next((line for line in run_pass(args.device, root, label, number_, output, args.strokes).splitlines() if "task result" in line), "no task result"), flush=True)
        try:
            convert_pass(output / "raw", output, builds[label], number_, device)
        except (OSError, ValueError, IndexError) as error:
            print(f"  failed: {error}; see {output / 'raw'}", flush=True)
            fail_pass(output, builds[label], number_, device, str(error))
    print(format_table(analyze_run(run_dir)))
    return run_dir


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")
    command = commands.add_parser("run", help="run the passes on a Windows PC and print the comparison")
    command.add_argument("--device", required=True, help="ssh host of the PC, also its name in the run layout")
    command.add_argument("--build", action="append", required=True, metavar="LABEL=DIR[=SHA]")
    command.add_argument("--passes", type=int, default=3)
    command.add_argument("--strokes", type=int, default=3)
    command.add_argument("--tier")
    command.add_argument("--refresh-hz", type=float)
    command.add_argument("--presentmon", default=PRESENTMON)
    command.add_argument("--run-id", default=datetime.datetime.now().strftime("windows-%Y%m%d-%H%M%S"))
    command.set_defaults(handler=run)
    return parser.parse_args(argv)


if __name__ == "__main__":
    args = parse()
    args.handler(args)

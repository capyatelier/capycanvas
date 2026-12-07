#!/usr/bin/env python3
"""Compare builds of the ctk Web app by the swapchain frames of its canvases during a pen circle, a two-finger pan and a toolbar hover.

Each version is built once with apps/layer-web-gpu/build.sh. bench-web.mjs serves it and drives one pass: on Linux in a fresh Chrome in the private display of tools/cdp.mjs,
on a reserved Android tablet in a tab it opens in the tablet's own Chrome over adb-forwarded DevTools, on its own origin. Motion starts when the launch cover is gone and
the page has acquired at least 12 swapchain textures and none for 500 ms, plus a 1 s settle. Frames are swapchain acquires summed over every canvas of the page, so builds that
split the UI from the content canvas compare with builds that compose it. Passes run in mirrored order (A B B A ...); Android adds one unmeasured pass per version. Passes
land in ~/capy-bench/runs/<run_id>/<device>/<version>/pass-<n>/ beside run.json, then the shared analyzer prints the comparison.

  python3 tools/performance/bench_web.py run --versions origin/main~3,origin/main
  tools/devices/devices.py reserve movinkpad11 --hours 0.6
  python3 tools/performance/bench_web.py run --device movinkpad11 --versions origin/main~3,origin/main
  tools/devices/devices.py release movinkpad11

A version is `REF` or `LABEL=REF`; two labels may name one commit. The build profile is dev-perf, the profile of the app's own development build; --profile web-release
builds the package's. The Linux display is 1440x900 at 60 Hz, so Linux rows are judged against the low tier.
"""
import argparse
import datetime
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

import bench_builds
from bench import parse_versions, pass_order
from bench_analyze import TIERS, analyze_run, format_table, reported_metric

TOOLS = Path(__file__).resolve().parent
DEVICES_TOOL = TOOLS.parents[1] / "tools/devices/devices.py"
SCRATCH = bench_builds.SCRATCH / "web"
RUNS = Path.home() / "capy-bench/runs"
PROFILE = "dev-perf"
WASM = "pkg/layer_web_gpu_bg.wasm"
LINUX = {"tier": "low", "refresh_hz": 60.0}
FRAMES_EVIDENCE = "swapchain acquires"
PASSES = 3
ANDROID_CHROME = "com.android.chrome/com.google.android.apps.chrome.Main"
ANDROID_PASS = f"""adb() {{ "$ADB" "$@"; }}
adb shell dumpsys power | grep -q 'mWakefulness=Awake' || {{ echo 'The tablet is asleep: wake and unlock it, then run again' >&2; exit 3; }}
if adb shell dumpsys window | grep -q 'isKeyguardShowing=true'; then echo 'The tablet is locked: unlock it, then run again' >&2; exit 3; fi
adb reverse tcp:$CAPY_WEB_PORT tcp:$CAPY_WEB_PORT >/dev/null && adb forward tcp:$CAPY_CDP_PORT localabstract:chrome_devtools_remote >/dev/null &&
  adb shell am start -n {ANDROID_CHROME} >/dev/null || exit 3
"$@" --port "$CAPY_WEB_PORT" --devtools "http://127.0.0.1:$CAPY_CDP_PORT"; code=$?
adb forward --remove tcp:$CAPY_CDP_PORT; adb reverse --remove tcp:$CAPY_WEB_PORT
exit $code"""


def build(spec, profile=PROFILE, scratch=SCRATCH, run=subprocess.run):
    target = bench_builds.resolve(spec["ref"])
    tree = bench_builds.source_tree(target)
    directory = scratch / target["label"]
    site, record_path = directory / f"site-{profile}", directory / f"build-{profile}.json"
    if record_path.exists() and (site / WASM).exists():
        record = json.loads(record_path.read_text())
        if record["commit"] == target["commit"] and record["wasm_sha256"] == bench_builds.sha256(site / WASM):
            print(f"cached {target['label']} {profile}: {site}", flush=True)
            return record
    directory.mkdir(parents=True, exist_ok=True)
    log = directory / f"build-{profile}.log"
    print(f"building {target['label']} ({target['commit'][:9]}) {profile}; log: {log}", flush=True)
    with log.open("w") as stream:
        code = run(["bash", "apps/layer-web-gpu/build.sh", str(site), profile], cwd=tree, stdout=stream, stderr=subprocess.STDOUT,
                   env=dict(os.environ, CARGO_TARGET_DIR=str(directory / "cargo"), CARGO_TERM_COLOR="never")).returncode
    if code:
        raise SystemExit(f"Build of {target['label']} failed; see {log}")
    record = {"commit": target["commit"], "profile": profile, "site": str(site), "wasm_sha256": bench_builds.sha256(site / WASM)}
    record_path.write_text(json.dumps(record, indent=2) + "\n")
    return record


def node_command(host, site, output):
    return [shutil.which("node") or "node", str(TOOLS / "bench-web.mjs"), "--site", str(site), "--output", str(output), "--host", host]


def pass_command(host, node, device=None):
    if host == "android":
        return [sys.executable, str(DEVICES_TOOL), "run", device, "--", "sh", "-c", ANDROID_PASS, "bench-web", *node]
    return node


def launch(command, log, timeout, env=None):
    with open(log, "w") as stream:
        process = subprocess.Popen(command, stdout=stream, stderr=subprocess.STDOUT, env=dict(os.environ, **(env or {})), start_new_session=True)
        try:
            return process.wait(timeout)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGTERM)
            return process.wait(30)


def step_of(phase, submits):
    turns = [done - begin for begin, done in submits if phase["begin_ms"] <= begin <= phase["end_ms"]]
    reported = {"main_busy_pct": reported_metric("median", [100 * phase["task_seconds"] / phase["wall_seconds"]], "sampled")}
    if turns:
        reported["submit_to_done_p50_ms"] = reported_metric("median", turns, "completed")
        reported["submit_to_done_p99_ms"] = reported_metric("p99", turns, "completed")
    return {"id": phase["id"], "status": "ok", "begin_ns": round(phase["begin_ms"] * 1e6), "end_ns": round(phase["end_ms"] * 1e6),
            "motion": [{"begin_ns": round(phase["begin_ms"] * 1e6), "end_ns": round(phase["end_ms"] * 1e6)}], "reported": reported}


def summarize(raw):
    first = min(phase["begin_ms"] for phase in raw["phases"])
    frames = [{"t_ns": round(at * 1e6), "surface": "canvas"} for _, at in raw["acquires"] if at >= first]
    return [step_of(phase, raw["submits"]) for phase in raw["phases"]], frames


def record_pass(output, raw, entry, name, tier):
    steps, frames = summarize(raw)
    (output / "frames.jsonl").write_text("".join(json.dumps(row) + "\n" for row in frames))
    (output / "pass.json").write_text(json.dumps(
        {"host": "web", "device": name, "commit": entry["commit"], "build": entry["wasm_sha256"][:12], "profile": entry["profile"], **tier,
         "pass": entry["pass"], "cold": False, "frames_evidence": FRAMES_EVIDENCE, "ready_ms": raw["ready_ms"], "viewport": raw["viewport"],
         "errors": raw["errors"], "steps": steps}, indent=1) + "\n")


def run(args, build=build, launch=launch, runs=RUNS):
    device = args.device
    if device and device not in TIERS:
        raise SystemExit(f"Unknown tablet {device}; add it to TIERS in bench_analyze.py")
    host, name = ("android", device) if device else ("linux", "web")
    tier = dict(zip(("tier", "refresh_hz"), TIERS[device])) if device else LINUX
    specs = parse_versions(args.versions)
    builds = {}
    for spec in specs:
        record = build(spec, args.profile)
        builds[spec["label"] or bench_builds.resolve(spec["ref"])["label"]] = record
    labels = list(builds)
    if len(labels) != len(specs) or len(labels) < 2:
        raise SystemExit("Give at least two versions with distinct labels")
    order = pass_order(labels, args.passes, quick=True)
    warmups = [{"version": label, "pass": 0, "cold": False} for label in labels] if host == "android" else []
    run_dir = runs / args.run_id
    (run_dir / name).mkdir(parents=True, exist_ok=True)
    report = {"schema": 1, "run_id": args.run_id, "host": "web", "web_host": host, "versions": labels, "devices": {name: dict(tier, device=device)},
              "builds": builds, "order": order, "date": datetime.date.today().isoformat(), "passes": []}
    write = lambda: (run_dir / "run.json").write_text(json.dumps(report, indent=2) + "\n")
    write()
    print(f"{run_dir / name}: {len(warmups) + len(order)} passes on {host}", flush=True)
    for entry in [*warmups, *order]:
        label = entry["version"]
        output = run_dir / name / label / (f"warmup-{label}" if not entry["pass"] else f"pass-{entry['pass']}")
        if output.exists():
            shutil.rmtree(output)
        output.mkdir(parents=True)
        print(f"{label} {'warm-up' if not entry['pass'] else 'pass ' + str(entry['pass'])}", flush=True)
        env = {"ADB": load_devices().adb()} if host == "android" else None
        code = launch(pass_command(host, node_command(host, builds[label]["site"], output), device), output / "runner.log", args.timeout * 60, env)
        problem = None
        if (output / "raw.json").exists():
            raw = json.loads((output / "raw.json").read_text())
            if entry["pass"]:
                record_pass(output, raw, {**builds[label], "pass": entry["pass"]}, name, tier)
            problem = f"{len(raw['errors'])} page errors" if raw["errors"] else None
        else:
            problem = f"no raw.json; see {output / 'runner.log'}"
        print(f"  exit {code}; {problem or 'ok'}", flush=True)
        report["passes"].append({"version": label, "pass": entry["pass"], "dir": str(output), "exit_code": code, "error": problem})
        write()
    print(format_table(analyze_run(run_dir)))
    return report


def load_devices():
    spec = importlib.util.spec_from_file_location("devices", DEVICES_TOOL)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")
    command = commands.add_parser("run", help="build the versions, then drive mirrored passes in a browser and analyze")
    command.add_argument("--versions", required=True, help="comma-separated REF or LABEL=REF, first is the baseline")
    command.add_argument("--device", help="devices.py tablet name; Chrome on that tablet instead of the private Linux display")
    command.add_argument("--passes", type=int, default=PASSES, help=f"passes per version (default {PASSES})")
    command.add_argument("--profile", default=PROFILE, help=f"Rust profile of the web build (default {PROFILE})")
    command.add_argument("--run-id", default=datetime.datetime.now().strftime("%Y%m%d-%H%M%S"))
    command.add_argument("--timeout", type=int, default=10, help="minutes to wait for each pass")
    args = parser.parse_args(argv)
    if args.passes < 1:
        parser.error("--passes must be at least 1")
    return args


if __name__ == "__main__":
    report = run(parse())
    raise SystemExit(int(any(item["error"] or item["exit_code"] for item in report["passes"])))

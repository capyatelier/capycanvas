#!/usr/bin/env python3
"""Run the cross-platform brush bench, reduce results and report target margins."""
import argparse
import datetime
import html
import json
import math
import os
import subprocess
import uuid
from collections import defaultdict
from pathlib import Path

from bench import pass_order, split
from bench_builds import SCRATCH, resolve, sha256
from bench_results import cell
from bench_fixtures import PHOTOS
from brush_bench_launch import (
    ARTIFACTS, LAUNCH, RESULTS_NAME, build_receipt, command, create_build_receipt, device_command, device_platform, launch_plan,
    timeout_for, source_photo, resolve_apple_device,
)
from brush_bench_plan import DEVICES, FUNCTIONAL_ONLY_DEVICES, LADDER_SIZES, SIZES, brushes, eligible, make_plan, read_plan, write_plan
from brush_bench_results import METRICS, PREVIEW_BIASED_METRICS, WEB_PROFILES, reduce, result_dirs

ROOT = SCRATCH / "brush-bench"
KINDS = ("screen", "deep", "ladder", "sustained")
STATUS_ORDER = {"invalid": 0, "rerun": 1, "miss": 2, "pass": 3}
METRIC_NAMES = dict(zip(METRICS, ("Fresh/s", "Gap p99", "Visible feedback (first ink)", "Stalls", "Lag p95", "Finish", "Next stroke")))


def reductions(paths):
    directories = result_dirs(paths)
    if not directories:
        raise ValueError("No result directories found")
    return [reduce(directory) for directory in directories]


def diagnostic_kind(plan, row):
    if plan["device"] in FUNCTIONAL_ONLY_DEVICES:
        return "functional"
    record = row.get("run_record") or {}
    for flag in ("profile", "detail"):
        requested = row.get(flag) if row.get(flag) is not None else plan.get(flag)
        if requested or record.get(flag):
            return flag
    return None


def worst_screen(reports, device, catalog):
    score, qualified = {}, set()
    tier = DEVICES[device][1]
    large = SIZES[tier][2]
    expected = {(brush["brush_id"], size) for brush in catalog
                for size in (None, min(large, 512) if brush["capped"] else large)}
    for report in reports:
        plan = report["meta"]["plan"]
        if plan["kind"] != "screen" or plan["device"] != device:
            continue
        for row in report["runs"]:
            if row["status"] not in ("pass", "miss") or diagnostic_kind(plan, row):
                continue
            identity = row["brush_id"]
            qualified.add((identity, row["size_px"]))
            margin = row["margin"] if row["margin"] is not None else -math.inf
            score[identity] = min(score.get(identity, margin), margin)
    missing = expected - qualified
    if missing:
        raise ValueError(f"{device} needs qualified screen measurements for {len(missing)} brush/size rows")
    return sorted(score, key=lambda identity: (score[identity], identity))[:10]


def build(args):
    profile = args.profile or (os.environ.get("CAPY_RUST_PROFILE", "dev-perf") if args.platform == "web" else "release")
    commit = resolve(args.commit)["commit"]
    print(create_build_receipt(args.build, args.platform, args.artifact, commit, profile, args.app_id))


def plans(args):
    catalog = brushes()
    followups = reductions(args.miss_results) if args.miss_results else []
    if args.profile and not followups:
        raise ValueError("Phase profiling requires --miss-results from a measurement sweep")
    if followups and (args.minimal or args.kind not in ("screen", "deep")):
        raise ValueError("Miss follow-ups use detail mode for screen or deep runs")
    followups = [report for report in followups if report["meta"]["plan"]["kind"] == args.kind]
    if args.miss_results and not followups:
        raise ValueError(f"No {args.kind} measurements in --miss-results")
    missed_devices = sorted({report["meta"]["plan"]["device"] for report in followups
                             if any(row["status"] == "miss" and not diagnostic_kind(report["meta"]["plan"], row) for row in report["runs"])})
    if followups and not missed_devices:
        raise ValueError(f"No missed {args.kind} rows in --miss-results")
    requested = [device for group in args.device for device in split(group)] if args.device else (
        missed_devices if followups else [device for device in DEVICES if device not in FUNCTIONAL_ONLY_DEVICES])
    unknown = set(requested) - DEVICES.keys()
    if unknown:
        raise ValueError(f"Unknown devices: {', '.join(sorted(unknown))}")
    selected = [device for device in dict.fromkeys(requested) if eligible(device, args.kind)]
    if args.device and set(selected) != set(requested):
        raise ValueError(f"{args.kind} does not apply to {', '.join(sorted(set(requested) - set(selected)))}")
    if args.kind == "deep" and not args.screen_results and not followups:
        raise ValueError("Deep plans require --screen-results with the screen's worst ten brushes per device")
    screens = reductions(args.screen_results) if args.kind == "deep" and not followups else []
    args.out.mkdir(parents=True, exist_ok=True)
    photo_hashes = {}
    for device in selected:
        missed = [row for report in followups if report["meta"]["plan"]["device"] == device
                  for row in report["runs"] if row["status"] == "miss" and not diagnostic_kind(report["meta"]["plan"], row)]
        if followups and not missed:
            raise ValueError(f"No missed {args.kind} rows for {device}")
        worst = ([row["brush_id"] for row in missed] if followups else worst_screen(screens, device, catalog)) if args.kind == "deep" else []
        plan = make_plan(device, args.kind, catalog, worst)
        if followups:
            ids = {row["run"] for row in missed}
            plan["runs"] = [run for run in plan["runs"] if run["run"] in ids]
            if {run["run"] for run in plan["runs"]} != ids:
                raise ValueError(f"Missed rows for {device} do not match the current sweep plan")
            plan.update(detail=True, profile=args.profile)
            for run in plan["runs"]:
                run.update(detail=True, profile=args.profile)
        photo = args.photo_dir / plan["document"]["path"]
        if photo.is_file():
            if photo not in photo_hashes:
                photo_hashes[photo] = sha256(photo)
            plan["document"]["sha256"] = photo_hashes[photo]
        print(write_plan(args.out / f"{device}-{args.kind}.json", plan))


def run_one(plan, build_dir, directory, owner, device_id):
    directory.mkdir(parents=True, exist_ok=False)
    plan = dict(plan, run_id=f"{plan['name']}-{uuid.uuid4().hex[:12]}")
    plan_path = write_plan(directory / "plan.json", plan)
    out = directory / RESULTS_NAME
    build = build_receipt(build_dir, plan["platform"])
    print(f"{plan['device']} {build['commit'][:10]}: {len(plan['runs'])} runs; {out}", flush=True)
    try:
        launch_plan(plan, plan_path, build_dir, out, owner, device_id)
        report = reduce(out)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        (directory / "launch-failure.json").write_text(json.dumps({"plan": plan, "build": build, "error": str(error)}, indent=2) + "\n")
        raise RuntimeError(f"{error}. Raw evidence retained in {directory}") from error
    (directory / "reduced.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
    return report


def run_ladder(plan, build_dir, directory, owner, device_id):
    active = {row["brush_id"] for row in plan["runs"]}
    results = {str(row["brush_id"]): {"brush_name": row["brush_name"], "last_pass_px": None, "stopped": None}
               for row in plan["runs"] if row["size_px"] == LADDER_SIZES[0]}
    directory.mkdir(parents=True, exist_ok=False)
    destination = directory / "ladder-summary.json"
    for size in LADDER_SIZES:
        rows = [row for row in plan["runs"] if row["size_px"] == size and row["brush_id"] in active]
        if not rows:
            break
        rung = dict(plan, runs=rows)
        report = run_one(rung, build_dir, directory / str(size), owner, device_id)
        for row in report["runs"]:
            identity = row["brush_id"]
            result = results[str(identity)]
            placement = row.get("ladder_placement")
            if placement is not None:
                path = placement["path"]
                document = [value for point in placement["path_document"] for value in point]
                geometry = [*path, *document]
                previous = result.setdefault("trajectory", geometry)
                zoom = placement["zoom"]
                previous_zoom = result.setdefault("zoom", zoom)
                if (len(geometry) != len(previous) or any(not math.isclose(a, b, rel_tol=1e-5, abs_tol=.5)
                        for a, b in zip(geometry, previous)) or not math.isclose(zoom, previous_zoom, rel_tol=.001)):
                    row["status"] = "invalid"
                    row["margin"] = None
                    row["issues"].append("Ladder screen or document trajectory or camera zoom changed from the first rung")
                if placement["footprint_clipped"]:
                    result.setdefault("clipped_rungs", []).append(size)
            if row["status"] == "pass":
                result["last_pass_px"] = size
            else:
                result["stopped"] = {"size_px": size, "status": row["status"], "margin": row["margin"], "issues": row["issues"]}
                active.remove(identity)
        summary = {"device": plan["device"], "build": report.get("meta", {}).get("build", {}).get("commit"), "brushes": results}
        destination.write_text(json.dumps(summary, indent=2) + "\n")
    return results


def run(args):
    plan = read_plan(args.plan)
    if args.device != plan["device"]:
        raise ValueError(f"Plan is for {plan['device']}, requested {args.device}")
    photo = source_photo(plan, args.photo_dir)
    if photo:
        plan = dict(plan, document=dict(plan["document"], path=str(photo), sha256=sha256(photo)))
    builds = [path.resolve() for path in args.build]
    if len(builds) > 2:
        raise ValueError("Run one build or two builds in ABBA order")
    for build in builds:
        build_receipt(build, plan["platform"])
    platform = device_platform(plan)
    if args.device_id and platform != "apple":
        raise ValueError("--device-id is for choosing the physical Apple device")
    device_id = resolve_apple_device(plan, args.device_id) if platform == "apple" else None
    out = (args.out or ROOT / "runs" / args.device / datetime.datetime.now().strftime("%Y%m%d-%H%M%S")).resolve()
    out.mkdir(parents=True, exist_ok=False)
    reservation = None
    target = device_id or plan["target_device"]
    order = pass_order(list(range(len(builds))), 2 if len(builds) == 2 else 1, quick=True)
    if platform:
        reservation = device_command(platform, args.owner)
        hours = max(1, timeout_for(plan) * len(order) / 3600)
        command(reservation + ["reserve", target, "--hours", str(hours), "--note", f"brush bench {plan['kind']}"])
    try:
        for index, entry in enumerate(order, start=1):
            directory = out / f"{index:02d}-{'AB'[entry['version']]}"
            handler = run_ladder if plan["kind"] == "ladder" else run_one
            handler(plan, builds[entry["version"]], directory, args.owner, device_id)
    finally:
        if reservation:
            command(reservation + ["release", target])
    print(out)


def launch(args):
    plan = read_plan(args.plan)
    build = build_receipt(args.build, plan["platform"])
    LAUNCH[plan["platform"]](args.plan, plan, build, args.out, timeout_for(plan))


def reduce_command(args):
    report = reduce(args.directory)
    value = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(value)
        print(args.out)
    else:
        print(value, end="")


def format_number(value):
    return "—" if value is None else str(cell(value))


def margin_color(status, margin):
    if status not in ("pass", "miss") or margin is None:
        return ""
    hue = 145 if status == "pass" else 0
    lightness = 20 + min(abs(margin), 1) * 13
    return f" style=\"background:hsl({hue} 45% {lightness:.0f}% )\""


def report_html(reports, failures=(), ladders=()):
    devices, names, cells = set(), {}, defaultdict(list)
    details, diagnostics, sustained, rebuilds, environments = [], [], [], [], defaultdict(set)
    escape = html.escape
    for report in reports:
        plan, build = report["meta"]["plan"], report["meta"]["build"]
        identity = report.get("device_identity")
        model = f" ({identity['model']})" if isinstance(identity, dict) and identity.get("model") else ""
        device = f"{plan['device']}{model} · {build['commit'][:10]}"
        for row in report["runs"]:
            diagnostic = diagnostic_kind(plan, row)
            if diagnostic is None:
                devices.add(device)
                environments[device].add((row.get("refresh_hz_start"), row.get("refresh_hz_end"),
                                          row.get("thermal_start", "unknown"), row.get("thermal_end", "unknown"),
                                          tuple(dict.fromkeys(row["thermal_repeats"]))))
                brush = row["brush_id"]
                names[brush] = row["brush_name"]
                cells[brush, device].append(row)
            for rebuild in row["rebuild_events"]:
                rebuilds.append(f"<li>{escape(row['brush_name'])} · {escape(device)} · {escape(row['run'])} — "
                                f"{escape(json.dumps(rebuild['detail'], ensure_ascii=False))}</li>")
            variants = [(row, "steady"), (row["cold"], "cold")]
            if not row.get("minutes"):
                variants.extend((repeat, f"repeat {repeat['repeat'] + 1}") for repeat in row["repeats"] if repeat["status"] != "pass")
            if row.get("minutes"):
                title = f"{row['brush_name']} · {device} · {row['observation_source']}"
                if diagnostic:
                    title += f" · {diagnostic}"
                if row["preview_biased"]:
                    title += " · possibly preview-biased"
                minutes = []
                for minute in row["minutes"]:
                    minutes.append(f"<tr><td>{minute['minute']}</td><td>{format_number(minute['metrics']['fresh_per_s'])}</td>"
                                   f"<td>{format_number(minute['completed_canvas_per_s'])}</td>"
                                   f"<td>{format_number(minute['metrics']['gap_p99_ms'])}</td>"
                                   f"<td>{escape(', '.join(minute['thermal_repeats']))}</td>"
                                   f"<td class=\"{minute['status']}\">{minute['status']}</td></tr>")
                sustained.append(f"<h3>{escape(title)}</h3><table><thead><tr><th>Minute</th><th>Fresh/s</th>"
                                 f"<th>Completed/s</th><th>Gap p99</th><th>Repeat thermal</th><th>Status</th></tr></thead><tbody>{''.join(minutes)}</tbody></table>")
                variants.extend((minute, f"minute {minute['minute']}") for minute in row["minutes"])
            for variant, label in variants:
                if variant is None or (variant["status"] == "pass" and label != "steady"):
                    continue
                if variant["status"] == "pass" and not diagnostic and row["observation_source"] != "gpu_done":
                    continue
                resolved = row["resolved_size_px"]
                size = f"{resolved:g} px" if resolved is not None else "unresolved size"
                if row["size_px"] is None:
                    size = "default (" + size + ")"
                title = f"{row['brush_name']} · {device} · {size} · {row['gesture']} · {row['zoom']} · {label}"
                if diagnostic:
                    title += f" · {diagnostic}"
                values = []
                for metric in METRICS:
                    measured = variant["metrics"][metric]
                    status = variant["verdicts"].get(metric)
                    if measured is not None:
                        metric_name = METRIC_NAMES[metric]
                        if metric == "fresh_per_s" and row["observation_source"] == "gpu_done":
                            metric_name = "Refresh-binned fresh/s"
                        if row["preview_biased"] and metric in PREVIEW_BIASED_METRICS:
                            metric_name += " (possibly preview-biased)"
                        values.append(f"<li class=\"{'pass' if status is True else 'miss' if status is False else 'unscored'}\">{metric_name} "
                                      f"{format_number(measured)} / {format_number(row.get('sweep_targets', report['sweep_targets'])[metric])}</li>")
                causes = ", ".join(f"{cause}: {count}" for cause, count in sorted(variant["stages"].items())) or "No late fresh updates"
                layer = row.get("target_layer")
                layer_text = f"<p>Target layer: {escape(str(layer.get('label') or layer.get('layer')))}</p>" if isinstance(layer, dict) else ""
                issues = "".join(f"<li>{escape(issue)}</li>" for issue in variant["issues"] + variant["misses"])
                if (row.get("ladder_placement") or {}).get("footprint_clipped"):
                    issues += "<li>Brush footprint was clipped to the visible region.</li>"
                repeats = row["repeats"]
                if "minute" in variant:
                    first = (variant["minute"] - 1) * 10
                    repeats = repeats[first:first + 10]
                contact_rows = variant.get("contact_rows", [contact for repeat in repeats for contact in repeat["contact_rows"]])
                largest = sorted((late for contact in contact_rows for late in contact["late"]),
                                 key=lambda late: late["gap_ms"], reverse=True)[:5]
                late_rows = "".join(f"<li>{late['gap_ms']:.1f} ms — {escape(late['cause'])}; render CPU "
                                    f"{format_number(late['render_cpu_ms'])} ms, owner elapsed {format_number(late['owner_ms'])} ms, "
                                    f"engine elapsed {format_number(late['engine_ms'])} ms, "
                                    f"GPU measured {format_number(late['gpu_ms'])} ms, "
                                    f"submit to GPU done {format_number(late['submit_to_done_ms'])} ms, "
                                    f"present {late['present_id']}</li>" for late in largest)
                phase_text = ("<p>GPU phase timings unavailable on this device.</p>"
                              if report["meta"]["device"].get("phases_unavailable") is True else "")
                completion_text = (f"<p>Raw completions/s {format_number(variant['completions_per_s'])}</p>"
                                   if row["observation_source"] == "gpu_done" else "")
                destination = diagnostics if diagnostic else details
                destination.append(f"<details><summary>{escape(title)} <strong>{variant['status']}</strong></summary>"
                               f"<ul>{''.join(values)}</ul><p>Late updates — {escape(causes)}</p>"
                               f"<ul>{issues}</ul>{layer_text}<p>Timing source: {escape(row['observation_source'])}; "
                               f"confirmed coverage {row['coverage']['confirmed_fraction']:.1%}; "
                               f"completed canvas/s {format_number(variant['completed_canvas_per_s'])}</p>{completion_text}{phase_text}"
                               f"<ul>{late_rows}</ul>"
                               f"<p>{escape(report['directory'])}</p></details>")
    devices = sorted(devices)
    lines = []
    for brush in sorted(names, key=lambda identity: names[identity].casefold()):
        cells_html = []
        for device in devices:
            rows = cells[brush, device]
            if not rows:
                cells_html.append("<td>—</td>")
                continue
            worst = min(rows, key=lambda row: (STATUS_ORDER[row["status"]],
                                               row["margin"] if row["margin"] is not None else -math.inf))
            margin = worst["margin"]
            label = f"{margin:+.0%}" if margin is not None else worst["status"]
            bias = " · possibly preview-biased" if worst["preview_biased"] else ""
            cells_html.append(f"<td class=\"{worst['status']}\"{margin_color(worst['status'], margin)}>{escape(label)}"
                              f"<small>{worst['status']} · {worst['observation_source']}{bias}</small></td>")
        lines.append(f"<tr><th>{escape(names[brush])}</th>{''.join(cells_html)}</tr>")
    headings = "".join(f"<th>{escape(device)}</th>" for device in devices)
    facts = "".join(f"<li>{escape(device)} — {format_number(start) if start is not None else 'unknown'} → "
                    f"{format_number(end) if end is not None else 'unknown'} Hz, thermal "
                    f"{escape(thermal_start)} → {escape(thermal_end)}; repeat states {escape(', '.join(heat) or 'unknown')}</li>"
                    for device, records in sorted(environments.items())
                    for start, end, thermal_start, thermal_end, heat in sorted(records, key=str))
    ladder_rows = []
    for ladder in ladders:
        heading = f"{ladder['device']} · {str(ladder['build'])[:10]}"
        for brush in ladder["brushes"].values():
            stop = brush["stopped"]
            last = brush["last_pass_px"]
            status = stop["status"] if stop else "pass" if last == LADDER_SIZES[-1] else "unfinished"
            description = f"{stop['size_px']} px · {status}" if stop else status
            if stop and stop["issues"]:
                description += " · " + "; ".join(stop["issues"])
            if brush.get("clipped_rungs"):
                description += " · footprint clipped at " + ", ".join(str(size) for size in brush["clipped_rungs"])
            ladder_rows.append(f"<tr><th>{escape(brush['brush_name'])}</th><td>{escape(heading)}</td>"
                               f"<td>{str(last) + ' px' if last is not None else '—'}</td>"
                               f"<td class=\"{status}\">{escape(description)}</td></tr>")
    ladder_html = ("<h2>Size ladder</h2><table><thead><tr><th>Brush</th><th>Device</th><th>Largest passing size</th>"
                   "<th>First nonpass or completion</th></tr></thead><tbody>" + "".join(ladder_rows) + "</tbody></table>") if ladder_rows else ""
    failure_html = "".join(f'<p class="invalid">{escape(failure)}</p>' for failure in failures)
    sustained_html = "<h2>Sustained minute results</h2>" + "".join(sustained) if sustained else ""
    rebuild_html = "<h2>Drawing rebuilds</h2><ul>" + "".join(rebuilds) + "</ul>" if rebuilds else ""
    detail_html = "".join(details) or "<p>No measured misses in the supplied runs.</p>"
    heatmap_html = (f'<div class="table-wrap"><table><thead><tr><th>Brush</th>{headings}</tr></thead><tbody>{"".join(lines)}</tbody></table></div>'
                    if devices else "<p>No measurement sweep rows in the supplied runs.</p>")
    diagnostic_html = "<h2>Functional and diagnostic runs</h2>" + "".join(diagnostics) if diagnostics else ""
    return f'''<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Brush bench results</title><style>
body{{font:15px system-ui,sans-serif;background:#141819;color:#e9eeee;margin:24px}}
h1,h2{{font-weight:600}} .table-wrap{{overflow:auto}} table{{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums}}
th,td{{padding:8px 12px;text-align:center;border-bottom:1px solid #384041}} th:first-child{{text-align:left;position:sticky;left:0;background:#141819}}
thead{{position:sticky;top:0;background:#202626}} small{{display:block}}
td.pass{{background:#224c38}}td.miss{{background:#773a3a}}td.rerun{{background:#705022}}td.invalid{{background:#4d454c}}
li.pass{{color:#9fe5b8}}li.miss{{color:#ffaaa2}}details{{padding:10px;border-bottom:1px solid #384041}}
</style></head><body><h1>Brush bench results</h1>
<p>Worst steady margin to the sweep targets across measured sizes and gestures. Confirmed shown timing and GPU-done timing are labelled separately. Completed/s counts successful GPU-done canvas updates. Invalid and rerun rows require review. Cold contacts are reported separately.</p>
<p>First ink measures visible feedback. Predictions or partial landings may advance the ink mark, so lag p95, fresh/s and gap p99 are possibly preview-biased throughout the sweep. Real-sample latency certification is unavailable.</p><ul>{facts}</ul>
{heatmap_html}
{ladder_html}
{sustained_html}{rebuild_html}
<h2>Misses and incomplete runs</h2>{detail_html}
{diagnostic_html}{failure_html}
</body></html>'''


def report(args):
    reports, failures, ladders = [], [], []
    for directory in result_dirs(args.directories):
        try:
            reports.append(reduce(directory))
        except (OSError, ValueError, KeyError) as error:
            failures.append(f"{directory}: invalid results — {error}")
    for directory in args.directories:
        for path in directory.rglob("ladder-summary.json"):
            ladders.append(json.loads(path.read_text()))
        for path in directory.rglob("launch-failure.json"):
            failure = json.loads(path.read_text())
            failures.append(f"{path.parent}: {failure['error']}")
    if not reports and not failures and not ladders:
        raise ValueError("No result directories or launch-failure receipts found")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(report_html(reports, failures, ladders))
    print(args.out)


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    receipt = sub.add_parser("build", help="write the receipt for an already built bench artifact")
    receipt.add_argument("--build", type=Path, required=True)
    receipt.add_argument("--platform", choices=ARTIFACTS, required=True)
    receipt.add_argument("--artifact", type=Path, help="artifact path inside the build directory")
    receipt.add_argument("--commit", required=True, help="built source revision")
    receipt.add_argument("--profile", choices=WEB_PROFILES)
    receipt.add_argument("--app-id", help="bench application identity, when different from the platform default")
    receipt.set_defaults(handler=build)
    generate = sub.add_parser("plans", help="generate sweep plans")
    generate.add_argument("--kind", choices=KINDS, required=True)
    generate.add_argument("--device", action="append", default=[], help="device name(s), default all eligible")
    generate.add_argument("--screen-results", type=Path, nargs="+", default=[])
    generate.add_argument("--photo-dir", type=Path, default=PHOTOS, help="standard tier JPEG directory for fixture hashes")
    generate.add_argument("--miss-results", type=Path, nargs="+", default=[], help="write detail-mode follow-ups for missed screen or deep rows")
    generate.add_argument("--profile", action="store_true", help="enable GPU phase timing for --miss-results follow-ups")
    generate.add_argument("--minimal", action="store_true", help="explicitly select the default minimal measurement mode")
    generate.add_argument("--out", type=Path, required=True)
    generate.set_defaults(handler=plans)
    runner = sub.add_parser("run", help="launch a bench build and collect results")
    runner.add_argument("--device", required=True)
    runner.add_argument("--device-id", help="physical Apple UDID when several devices are attached")
    runner.add_argument("--plan", type=Path, required=True)
    runner.add_argument("--build", type=Path, action="append", required=True, help="repeat for ABBA")
    runner.add_argument("--out", type=Path)
    runner.add_argument("--photo-dir", type=Path, default=PHOTOS, help="directory of standard tier reference JPEGs")
    runner.add_argument("--owner", default=os.environ.get("CAPY_DEVICE_OWNER", "brush_bench"))
    runner.set_defaults(handler=run)
    reducer = sub.add_parser("reduce", help="reduce one results directory")
    reducer.add_argument("directory", type=Path)
    reducer.add_argument("--out", type=Path)
    reducer.set_defaults(handler=reduce_command)
    reporter = sub.add_parser("report", help="write a static heat map of supplied results")
    reporter.add_argument("directories", type=Path, nargs="+")
    reporter.add_argument("--out", type=Path, default=Path("brush-bench-report.html"))
    reporter.set_defaults(handler=report)
    internal = sub.add_parser("_launch", help=argparse.SUPPRESS)
    internal.add_argument("plan", type=Path)
    internal.add_argument("build", type=Path)
    internal.add_argument("out", type=Path)
    internal.set_defaults(handler=launch)
    return parser.parse_args(argv)


def main():
    args = parse()
    try:
        args.handler(args)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(str(error)) from error


if __name__ == "__main__":
    main()

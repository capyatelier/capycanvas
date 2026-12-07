#!/usr/bin/env python3
"""Shared bench-chain helpers, and analysis and publication of bench runs; see docs/performance/measuring.md#bench-chain."""
import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHAIN = Path(__file__).with_name("bench-chain.json")
PASS_MINUTES = 3


def pass_order(versions, passes, quick=False):
    return [{"version": version, "pass": round + 1, "cold": round == 0 and not quick}
            for round in range(passes) for version in (versions if round % 2 == 0 else versions[::-1])]


def step_closure(steps, wanted):
    ids = [step["id"] for step in steps]
    unknown = sorted(set(wanted) - set(ids))
    if unknown:
        raise ValueError("Unknown steps: " + ", ".join(unknown))
    keep, opens, recent = set(wanted), {}, None
    for step in steps:
        if step["do"] == "launch":
            keep.add(step["id"])
        elif step["do"] == "open":
            opens[step["document"]] = recent = step["id"]
        elif step["id"] in wanted:
            keep.update(filter(None, [recent, *(opens.get(tab) for tab in step.get("tabs", []))]))
    return [identity for identity in ids if identity in keep]


def split(text):
    return list(dict.fromkeys(item.strip() for item in text.split(",") if item.strip()))


def parse_versions(text):
    return [{"ref": ref, "label": label or None} for label, _, ref in (item.rpartition("=") for item in split(text))]


def document_files(chain, steps, photo, fixtures):
    from bench_fixtures import file_name
    names = dict.fromkeys(step["document"] for step in chain["steps"] if step["do"] == "open" and (steps is None or step["id"] in steps))
    files, missing = {}, []
    for name in names:
        fixture = chain["documents"][name].get("fixture")
        if fixture:
            path, source = fixtures and Path(fixtures) / file_name(fixture), f"--fixtures DIR with {file_name(fixture)}"
        else:
            path, source = photo and Path(photo), "--photo"
        if not path or not path.is_file():
            missing.append(f"{name} ({path or source})")
        files[name] = path
    if missing:
        raise ValueError("Missing documents: " + ", ".join(missing))
    return files


def check_free_disk(device, free_bytes, files, chain, copies=1):
    need = copies * sum(Path(path).stat().st_size for path in files) + chain.get("free_disk_gib", 0) * (1 << 30)
    if free_bytes < need:
        raise SystemExit(f"{device} has {free_bytes / (1 << 30):.1f} GiB free but this chain needs {need / (1 << 30):.1f} GiB "
                         f"({copies}x the documents and {chain.get('free_disk_gib', 0)} GiB for the app); free some space first")


def analyze(args):
    from bench_analyze import analyze_run, format_table
    print(format_table(analyze_run(args.run_dir)))


def publish(args):
    from bench_results import publish
    for path in publish(args.run_dir, ROOT):
        print(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, metavar="command")
    for name, handler, summary in [("analyze", analyze, "summarize a run and print the comparison table"),
                                   ("publish", publish, "append a run's rows to docs/performance/results/<device>.csv")]:
        command = commands.add_parser(name, help=summary)
        command.add_argument("run_dir", type=Path)
        command.set_defaults(handler=handler)
    args = parser.parse_args()
    raise SystemExit(args.handler(args))


if __name__ == "__main__":
    main()

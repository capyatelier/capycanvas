#!/usr/bin/env python3
"""Compare candidate phone captures against a reference manifest."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys


def image_path(path):
    suffix = ".allocations.json"
    return path.with_name(path.name[:-len(suffix)] + ".png") if path.name.endswith(suffix) else path.with_suffix(".png")


def compare_pixels(reference, candidate, output):
    output.mkdir(parents=True, exist_ok=True)
    result = subprocess.run([sys.executable, str(Path(__file__).with_name("compare.py")),
        str(reference), str(candidate), "--output", str(output), "--sheet"], capture_output=True, text=True)
    if result.returncode not in (0, 1) or not result.stdout.strip():
        raise ValueError(result.stderr.strip() or "Pixel comparison failed")
    return json.loads(result.stdout)


CAPTURE_FIELDS = ("family", "state", "case", "theme", "text_size", "fixture")


def capture_key(value):
    return tuple(float(value[key]) if key == "text_size" else value[key] for key in CAPTURE_FIELDS)


def manifest_captures(manifest, candidates, coverage=None):
    source = json.loads(manifest.read_text())
    references = {}
    for entry in sorted(source["references"], key=lambda entry: entry.get("duplicate_of") is not None):
        references.setdefault(capture_key(entry), entry)
    index_path = candidates / "index.json"
    metadata = json.loads(index_path.read_text()) if index_path.exists() else {}
    coverage = coverage if coverage is not None else metadata.get("coverage")
    if coverage is None:
        coverage = {"families": sorted({key[0] for key in references}), "cases": sorted({key[2] for key in references})}
    if not isinstance(coverage, dict) or set(coverage) != {"families", "cases"} or any(
        not isinstance(coverage[key], list) or not coverage[key] or any(not isinstance(value, str) or not value for value in coverage[key])
        for key in ("families", "cases")):
        raise ValueError("Declare nonempty coverage families and cases; state subsets are not supported")
    if set(coverage["families"]) - {key[0] for key in references} or set(coverage["cases"]) - {key[2] for key in references}:
        raise ValueError("Declared coverage is absent from the reference manifest")
    included = lambda key: key[0] in coverage["families"] and key[2] in coverage["cases"]
    references = {key: entry for key, entry in references.items() if included(key)}
    if not references:
        raise ValueError("Declared coverage contains no reference captures")
    failures = []
    for key in ("required_unverified", "failed_cases", "fixture_skips", "skipped_tests", "unreachable"):
        if metadata.get(key):
            failures.append({"field": key, "value": metadata[key]})
    results = metadata.get("fixture_results")
    if results is not None and (not results.get("passedTests") or results.get("skippedTests") or results.get("failedTests")):
        failures.append({"field": "fixture_results", "value": results})
    records = {}
    for path in sorted(candidates.rglob("*.json")):
        value = json.loads(path.read_text())
        if not isinstance(value, dict) or value.get("schema_version") != 1 or "family" not in value:
            continue
        if not all(field in value for field in CAPTURE_FIELDS):
            raise ValueError(f"Incomplete capture identity: {path}")
        key = capture_key(value)
        if key in records:
            raise ValueError(f"Duplicate candidate capture key: {records[key][0]} and {path}")
        records[key] = (path, value)
        if value.get("required_unverified"):
            failures.append({"field": "required_unverified", "candidate": str(path), "value": value["required_unverified"]})
        if not included(key):
            failures.append({"field": "outside_coverage", "candidate": str(path)})
        if not image_path(path).is_file():
            failures.append({"field": "missing_image", "candidate": str(path)})
    if "captures" in metadata and {str(path.resolve()) for path, _ in records.values()} != {
        str((Path(path) if Path(path).is_absolute() else candidates / path).resolve()) for path in metadata["captures"]
    }:
        failures.append({"field": "captures", "value": "Capture index does not match capture metadata files"})
    missing = sorted(references.keys() - records.keys())
    if missing:
        failures.append({"field": "missing_candidates", "keys": [list(key) for key in missing]})
    if records.keys() - references.keys():
        failures.append({"field": "missing_references", "keys": [list(key) for key in sorted(records.keys() - references.keys())]})
    return references, records, dict(coverage, passed=bool(records) and not failures, failures=failures)


def compare_manifest(manifest, candidates, output, coverage=None):
    references, records, coverage = manifest_captures(manifest, candidates, coverage)
    states = []
    for key, (path, value) in records.items():
        state = {field: value[field] for field in CAPTURE_FIELDS}
        state["candidate"] = str(image_path(path))
        entry = references.get(key)
        if entry is None:
            state["status"] = "missing"
        else:
            identity = json.dumps(key, separators=(",", ":"))
            directory = output / value["family"] / value["case"] / (value["state"] + "-" + hashlib.sha256(identity.encode()).hexdigest()[:8])
            state["reference"] = entry["png"]
            try:
                pixels = compare_pixels(Path(entry["png"]), image_path(path), directory)
                state.update(status="compared", sheet=str((directory / "sheet.png").relative_to(output)),
                             different_fraction=pixels["exact_different_fraction"], passed=pixels["passed"])
            except ValueError as error:
                state.update(status="error", error=str(error))
        states.append(state)
    for key in sorted(references.keys() - records.keys()):
        states.append(dict(zip(CAPTURE_FIELDS, key), reference=references[key]["png"], status="missing_candidate"))
    output.mkdir(parents=True, exist_ok=True)
    pixels_passed = bool(states) and all(state.get("passed") is True for state in states)
    report = {"manifest": str(manifest), "candidates": str(candidates), "coverage": coverage, "states": states,
              "pairing_passed": coverage["passed"], "pixels_passed": pixels_passed,
              "passed": coverage["passed"] and pixels_passed}
    (output / "index.json").write_text(json.dumps(report, indent=2) + "\n")
    rows = ["| Family | Case | State | Status | Different pixels | Sheet |", "| --- | --- | --- | --- | --- | --- |"]
    for state in states:
        fraction = f"{state['different_fraction']:.4f}" if "different_fraction" in state else ""
        sheet = f"[sheet]({state['sheet']})" if "sheet" in state else state.get("error", "")
        rows.append(f"| {state['family']} | {state['case']} | {state['state']} | {state['status']} | {fraction} | {sheet} |")
    (output / "index.md").write_text("\n".join(rows) + "\n")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", required=True, type=Path, help="Reference manifest JSON")
    parser.add_argument("--candidate", required=True, type=Path, help="Candidate capture directory")
    parser.add_argument("--scope-family", action="append")
    parser.add_argument("--scope-case", action="append")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    try:
        if bool(args.scope_family) != bool(args.scope_case):
            raise ValueError("Declare both --scope-family and --scope-case")
        coverage = {"families": args.scope_family, "cases": args.scope_case} if args.scope_family else None
        report = compare_manifest(args.reference, args.candidate, args.output, coverage)
        print(json.dumps(report, indent=2))
        return 0 if report["passed"] else 1
    except (ValueError, KeyError, OSError, TypeError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())

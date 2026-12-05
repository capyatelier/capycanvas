import hashlib
import json
import re
from pathlib import Path


def _sha(path):
    with Path(path).open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def _read(path):
    return json.loads(Path(path).read_text())


def _require(condition, message):
    if not condition:
        raise ValueError(message)


def source_seal(root, frozen, command):
    root, frozen = Path(root), Path(frozen)
    run, build = _read(root / "run.json"), _read(frozen)
    receipt = _read(command)
    argv = receipt.get("argv") if isinstance(receipt, dict) else receipt
    _require(isinstance(argv, list) and all(isinstance(word, str) for word in argv), f"{command}: missing controller command")
    def argument(name):
        _require(argv.count(name) == 1 and argv.index(name) + 1 < len(argv), f"{command}: missing or ambiguous {name}")
        return argv[argv.index(name) + 1]
    _require(Path(argument("--out")).resolve() == root.resolve(), f"{command}: controller belongs to a different capture")
    _require(all(key in run for key in ("fixture", "hosts", "themes", "run_id", "states", "size", "scale", "reduced_motion")),
             f"{root}: capture inputs missing")
    product = build.get("original_native_tree", build.get("source_tree"))
    _require(isinstance(product, str) and re.fullmatch("[0-9a-f]{40}|[0-9a-f]{64}", product), f"{frozen}: missing original product tree")
    for host in run["hosts"]:
        binary = build["hosts"][host]
        _require(Path(argument("--" + host + "-exe")).resolve() == Path(binary["test"]).resolve(),
                 f"{command}: controller used a different {host} executable")
        for key in ("test", "helper"):
            _require(_sha(binary[key]) == binary[key + "_sha256"], f"{frozen}: changed {host} {key}")
    for path, digest in build.get("measurement_patch_sha256", {}).items():
        _require(_sha(path) == digest, f"{frozen}: changed measurement patch {path}")
    for path, digest in (("measurement_patch", "measurement_sha256"), ("parent_manifest", "parent_manifest_sha256")):
        if path in build:
            _require(_sha(build[path]) == build[digest], f"{frozen}: changed {path}")
    files = {}
    for host in run["hosts"]:
        for theme in run["themes"]:
            directory = root / host / theme
            if directory.is_dir():
                manifest = directory / "manifest.jsonl"
                if manifest.is_file():
                    states = set()
                    for line in manifest.read_text().splitlines():
                        if not line.strip():
                            continue
                        row = json.loads(line)
                        identity = (row.get("run_id"), row.get("host"), row.get("theme"))
                        _require(identity == (run["run_id"], host, theme), f"{manifest}: foreign capture row")
                        state = row["state"]
                        _require(state not in states, f"{manifest}: conflicting entries for {state}")
                        states.add(state)
                        if row.get("status") == "captured":
                            meta = directory / f"{state}.meta.json"
                            _require(meta.exists() and _read(meta) == row, f"{meta}: missing or conflicting native sidecar")
                            for field, suffix in (("png", ".png"), ("a11y", ".a11y.json"), ("inventory", ".inventory.json")):
                                if row.get(field):
                                    _require(Path(row[field]).resolve() == (directory / (state + suffix)).resolve(), f"{manifest}: foreign {field} for {state}")
                for item in directory.iterdir():
                    if item.suffix in (".png", ".json", ".jsonl"):
                        _require(item.resolve().parent == directory.resolve(), f"{item}: artifact outside native directory")
                        files[str(item.relative_to(root))] = _sha(item)
            for arm in (root / "session").glob(f"{host}-{theme}-*"):
                for name in ("run.log", "config/gtk-4.0/settings.ini", "fontconfig/fonts.conf"):
                    item = arm / name
                    if item.exists():
                        files[str(item.relative_to(root))] = _sha(item)
    fixture = run["fixture"]
    return {"run_id": run["run_id"], "run_sha256": _sha(root / "run.json"), "frozen_sha256": _sha(frozen),
            "command_sha256": _sha(command), "product": product, "fixture_sha256": _sha(fixture) if fixture not in (None, "none") else None,
            "native_files_sha256": hashlib.sha256(json.dumps(files, sort_keys=True).encode()).hexdigest()}


def _started(run_id):
    match = re.fullmatch(r"run-(\d{8}T\d{6}Z)-[a-zA-Z0-9]+", run_id)
    _require(match, f"{run_id}: cannot establish source acquisition order")
    return match[1]


def capture_errors(run, active):
    errors = []
    for item in run.get("capture_errors", []):
        host, theme, text = item["host"], item["theme"], item["error"]
        scopes = {(workspace, group) for h, t, workspace, group in active if (h, t) == (host, theme)}
        sections = list(re.finditer(r"(?m)^(paint|sketch|photo)/([a-z0-9-]+): ", text))
        if scopes and not sections:
            errors.append(f"{host}/{theme}: {text}")
        for index, section in enumerate(sections):
            if section.groups() in scopes:
                end = sections[index + 1].start() if index + 1 < len(sections) else len(text)
                errors.append(f"{host}/{theme}: {text[section.start():end].rstrip()}")
    return errors


class CaptureSources:
    def __init__(self, descriptor, original, output, expected_states):
        path = Path(descriptor).resolve(strict=True)
        records = _read(path)
        _require(isinstance(records, list) and len(records) > 1, "Capture sources must pin the original and at least one replacement")
        self.entries, self.roots, self.pairs = [], [], {}
        for index, item in enumerate(records):
            _require(isinstance(item, dict) and all(isinstance(item.get(k), str) and item[k] for k in ("root", "frozen", "command"))
                     and isinstance(item.get("seal"), dict), "Capture source is missing its root, frozen build, controller command or seal")
            root = (path.parent / item["root"]).resolve(strict=True)
            frozen = (path.parent / item["frozen"]).resolve(strict=True)
            _require(root not in self.roots and not output.is_relative_to(root), f"{root}: duplicate source or output inside native data")
            _require(index or root == original, "First capture source must be the original capture")
            command = (path.parent / item["command"]).resolve(strict=True)
            seal = source_seal(root, frozen, command)
            _require(seal == item["seal"], f"{root}: native capture, frozen build, fixture or capture inputs changed")
            run = _read(root / "run.json")
            _require(set(run["hosts"]) == {"gtk", "gpu"}, f"{root}: source must acquire both hosts")
            reference = (path.parent / item["font_controls"]).resolve() if item.get("font_controls") else root
            source = {"root": root, "run": run, "controls": reference, "frozen": str(frozen), "command": str(command), "seal": seal}
            self.roots.append(root)
            self.entries.append(source)
            if not index:
                continue
            base = self.entries[0]
            _require(_started(run["run_id"]) > _started(base["run"]["run_id"]), f"{root}: replacement is older than original")
            _require(all(entry["run"]["run_id"] != run["run_id"] for entry in self.entries[:-1]), f"{root}: conflicting source run ID")
            _require(seal["product"] == base["seal"]["product"], f"{root}: foreign product tree")
            _require(seal["fixture_sha256"] == base["seal"]["fixture_sha256"] and all(
                run.get(key) == base["run"].get(key) for key in ("fixture", "size", "scale", "reduced_motion", "utc_offset_minutes")),
                f"{root}: foreign capture inputs")
            _require(isinstance(item.get("reason"), str) and item["reason"].strip(), f"{root}: missing replacement reason")
            _require(item.get("states") and item.get("themes") and set(item["themes"]) <= set(run["themes"]), f"{root}: missing or foreign replacement scope")
            source["reason"] = item["reason"]
            states = expected_states(root, run["hosts"], item["themes"], item["states"])
            allowed = expected_states(root, run["hosts"], item["themes"], run["states"])
            _require(set(states) <= set(allowed), f"{root}: replacement states outside native acquisition")
            for theme in item["themes"]:
                for state in states:
                    key = theme, state
                    _require(key not in self.pairs, f"{root}: conflicting replacement for {theme}/{state}")
                    self.pairs[key] = source

    def for_cell(self, theme, state):
        return self.pairs.get((theme, state), self.entries[0])

    def records(self):
        return [{**entry["seal"], "root": str(entry["root"]), "frozen": entry["frozen"], "command": entry["command"],
                 "font_controls": str(entry["controls"]), "reason": entry.get("reason"),
                 "capture_errors": entry["run"].get("capture_errors", [])} for entry in self.entries]


def native_arm_valid(root, host, theme, workspace, group, original):
    arm = Path("session") / f"{host}-{theme}-{workspace}-{group}"
    for name in ("config/gtk-4.0/settings.ini", "fontconfig/fonts.conf"):
        current, reference = root / arm / name, original / arm / name
        if not current.is_file() or not reference.is_file() or current.read_bytes() != reference.read_bytes():
            return False
    path = root / arm / "run.log"
    if not path.is_file():
        return False
    text = path.read_text(errors="replace")
    results = re.findall(r"(?m)^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed;", text)
    return "test native_parity_capture" in text and bool(results) and results[-1] == ("ok", "1", "0")

#!/usr/bin/env python3
import argparse
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import json
import os
from pathlib import Path
import platform
import re
import shlex
import socket
import subprocess
import sys
import time
import tomllib


@dataclass(frozen=True)
class Suite:
    features: tuple = ()
    lib: bool = False
    skips: tuple = ()
    hosts: tuple = ("Linux", "Darwin", "Windows")
    gpu: bool = False


SUITES = {
    "ctk": Suite(),
    "ctk-runtime": Suite(),
    "layer-ui": Suite(),
    "layer-ui-kit": Suite(),
    "layer-core": Suite(),
    "layer-engine": Suite(),
    "layer-workspace": Suite(features=("native",)),
    "layer-ui-app": Suite(),
    "layer-ui-owner": Suite(lib=True, skips=(
        "composed_ui_adapter_pairs_strong_backdrops_across_35_publishes_and_validates_backdrop_source",
        "imported_picture_package_carries_the_preview_its_tile_shows",
        "closing_last_gallery_tab_paints_artwork_from_capture_and_settles_without_a_copy",
    )),
    "ctk-scene": Suite(lib=True),
    "ctk-wayland": Suite(lib=True, hosts=("Linux",)),
    "ctk-headless": Suite(lib=True),
    "ctk-web": Suite(lib=True),
    "layer-ui-driver": Suite(lib=True, gpu=True),
    "layer-host": Suite(lib=True, gpu=True),
    "layer-render-wgpu": Suite(lib=True, gpu=True),
}
SOFTWARE_THREAD_CAP = 24
TARGET_CHECKS = {
    "wasm32-unknown-unknown": ("check", "-p", "layer-web-gpu"),
    "aarch64-apple-ios": ("clippy", "-p", "ctk-apple", "--", "-D", "warnings"),
    "aarch64-apple-darwin": ("clippy", "-p", "ctk-apple", "-p", "layer-apple-gpu", "--", "-D", "warnings"),
}
CLIPPY = ("cargo", "clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings")
WORKSPACE_INPUTS = ("Cargo.toml", "Cargo.lock", ".cargo/", "vendor/", "assets/")
SOFTWARE_ICD = f"/usr/share/vulkan/icd.d/lvp_icd.{platform.machine()}.json"
ICD_VARIABLES = ("VK_DRIVER_FILES", "VK_ICD_FILENAMES")
DOC_FENCE = re.compile(r"^\s*//[/!]\s*```", re.MULTILINE)
FETCH_SECONDS = 60
LAND_ROUNDS = 3


def suite(name):
    return SUITES.get(name, Suite())


@dataclass(frozen=True)
class Binary:
    package: str
    label: str
    executable: str
    directory: str


class Workspace:
    def __init__(self, metadata):
        self.root = Path(metadata["workspace_root"])
        self.target = Path(metadata["target_directory"])
        members = set(metadata["workspace_members"])
        packages = [package for package in metadata["packages"] if package["id"] in members]
        self.dirs = {package["name"]: Path(package["manifest_path"]).parent.relative_to(self.root).as_posix()
                     for package in packages}
        self.users = {name: set() for name in self.dirs}
        for package in packages:
            for dependency in package["dependencies"]:
                if dependency["name"] in self.users:
                    self.users[dependency["name"]].add(package["name"])

    @classmethod
    def load(cls, repo):
        command = ["cargo", "metadata", "--format-version", "1", "--no-deps"]
        return cls(json.loads(subprocess.run(command, cwd=repo, check=True, capture_output=True, text=True).stdout))

    def owner(self, path):
        owners = [name for name, directory in self.dirs.items() if path.startswith(directory + "/")]
        return max(owners, key=lambda name: len(self.dirs[name]), default=None)

    def touched(self, paths):
        names = set()
        for path in paths:
            owner = self.owner(path)
            if owner:
                names.add(owner)
            elif path.endswith(".rs") or path.startswith(WORKSPACE_INPUTS):
                return set(self.dirs)
        return names

    def affected(self, paths):
        found = self.touched(paths)
        pending = list(found)
        while pending:
            for user in self.users[pending.pop()] - found:
                found.add(user)
                pending.append(user)
        return found

    def shared(self, first, second):
        return self.affected(first) & self.affected(second)


def say(message):
    print(f"{time.strftime('%H:%M:%S')} {message}", flush=True)


def git(repo, *args):
    result = subprocess.run(["git", "-C", str(repo), *args], capture_output=True, text=True)
    if result.returncode:
        raise SystemExit(f"git {' '.join(args)}: {result.stderr.strip()}")
    return result.stdout.rstrip()


def resolve(repo, ref):
    result = subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", "--quiet", f"{ref}^{{commit}}"],
                            capture_output=True, text=True)
    if result.returncode:
        raise SystemExit(f"{ref} does not name a commit in {repo}")
    return result.stdout.strip()


def changed(repo, base, head):
    return git(repo, "diff", "--name-only", "--no-renames", base, head).splitlines()


def dirt(status_lines, workspace):
    return [line for line in status_lines if not line.startswith("?? ") or workspace.touched([line[3:]])]


def unpinned(repo, workspace, sha):
    head = git(repo, "rev-parse", "HEAD")
    if head != sha:
        return f"HEAD is {head}, not {sha}"
    found = dirt(git(repo, "status", "--porcelain", "--untracked-files=all").splitlines(), workspace)
    return f"uncommitted changes: {'; '.join(found[:5])}" if found else None


def runnable(system):
    return [name for name, row in SUITES.items() if system in row.hosts and not row.gpu]


def narrowed(affected, system):
    chosen = [name for name in runnable(system) if name in affected]
    say(f"affected packages run here: {', '.join(chosen) or 'none'}")
    left = sorted(affected - set(chosen))
    if left:
        say(f"affected packages not run here: {', '.join(left)}; "
            "name them with --packages, GPU suites under tools/gpu-pick")
    return chosen


def cargo_environment(config, environ):
    chosen = {}
    for name, value in tomllib.loads(config).get("env", {}).items():
        entry = value if isinstance(value, dict) else {"value": value}
        if entry.get("force") or name not in environ:
            chosen[name] = str(entry["value"])
    return chosen


def display_allowed(environ):
    return environ.get("CAPY_GPU_ALLOW_DISPLAY") == "1"


def software_adapter(system, environ, icd):
    if system != "Linux" or display_allowed(environ) or any(name in environ for name in ICD_VARIABLES):
        return {}
    return dict.fromkeys(ICD_VARIABLES, icd) if Path(icd).is_file() else {}


def gpu_suites_allowed(system, environ):
    return system != "Linux" or display_allowed(environ) or "CAPY_GPU_LOCKED" in environ


def adapter_path(environ):
    return environ.get("VK_DRIVER_FILES") or environ.get("VK_ICD_FILENAMES") or "any installed Vulkan driver"


def thread_budget(cpus, binaries, cap):
    return max(1, min(cap, cpus // max(1, binaries)))


def thread_cap(gpu, on_software, configured):
    return SOFTWARE_THREAD_CAP if on_software and not gpu else configured


def test_binaries(package, lines):
    found = []
    for line in lines:
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") == "compiler-artifact" and message.get("executable") and message["profile"]["test"]:
            target = message["target"]
            found.append(Binary(package, f"{target['kind'][0]} {target['name']}", message["executable"],
                                str(Path(message["manifest_path"]).parent)))
    return found


def tally(text, status, label):
    passed, failures = 0, []
    for line in text.splitlines():
        if line.startswith("test result:"):
            passed += int(line.split()[3])
        elif line.startswith("test ") and line.rstrip().endswith(" ... FAILED"):
            failures.append(line[5:line.rindex(" ... FAILED")])
    if status and not failures:
        failures.append(f"{label} exited abnormally")
    return passed, failures


def has_doc_tests(directory):
    return any(DOC_FENCE.search(path.read_text(errors="replace")) for path in Path(directory, "src").rglob("*.rs"))


def separate(results, known):
    return {name: ([failure for failure in result["failures"] if failure not in known.get(name, ())],
                   [failure for failure in result["failures"] if failure in known.get(name, ())])
            for name, result in results.items()}


def selection_arguments(name):
    features = suite(name).features
    return ["-p", name, *(["--features", ",".join(features)] if features else [])]


def libtest_arguments(name, filters):
    return [*filters, *(argument for skip in suite(name).skips for argument in ("--skip", skip))]


def logged(command, log, cwd, env):
    with open(log, "w") as output:
        return subprocess.run(command, cwd=cwd, env=env, stdout=output, stderr=subprocess.STDOUT).returncode


def error_lines(path):
    return [line for line in Path(path).read_text(errors="replace").splitlines() if line.startswith("error")][:20]


class Gate:
    def __init__(self, repo, workspace, sha):
        self.repo, self.workspace, self.sha = repo, workspace, sha
        self.logs = workspace.target / "landing" / sha[:12]
        self.logs.mkdir(parents=True, exist_ok=True)
        config = Path(repo, ".cargo/config.toml")
        self.env = dict(os.environ, CARGO_TERM_COLOR="never",
                        **cargo_environment(config.read_text() if config.exists() else "", os.environ))
        adapter = software_adapter(platform.system(), self.env, SOFTWARE_ICD)
        self.software = dict(self.env, **adapter)
        self.on_software = bool(adapter)
        self.checks = {}
        self.started = time.monotonic()

    def cargo(self, name, command):
        log = self.logs / f"{name}.log"
        started = time.monotonic()
        status = logged(command, log, self.repo, self.env)
        self.checks[name] = "fail" if status else "pass"
        say(f"{self.checks[name]} {name} ({time.monotonic() - started:.0f}s)")
        for line in error_lines(log) if status else ():
            say(f"  {line}")
        return status == 0

    def build(self, name):
        log = self.logs / f"{name}-build.log"
        command = ["cargo", "test", "--locked", "--no-run", "--message-format=json-render-diagnostics",
                   *selection_arguments(name), *(["--lib"] if suite(name).lib else [])]
        result = subprocess.run(command, cwd=self.repo, env=self.env, capture_output=True, text=True)
        log.write_text(result.stderr)
        self.checks[f"build {name}"] = "fail" if result.returncode else "pass"
        if result.returncode:
            say(f"FAIL build {name}, see {log}")
            for line in error_lines(log):
                say(f"  {line}")
            return None
        return test_binaries(name, result.stdout.splitlines())

    def environment(self, name):
        return self.env if suite(name).gpu else self.software

    def doc(self, name, filters):
        log = self.logs / f"{name}-doc.log"
        command = ["cargo", "test", "--locked", "--doc", *selection_arguments(name), "--",
                   *libtest_arguments(name, filters)]
        return name, "doc", logged(command, log, self.repo, self.environment(name)), log

    def test(self, binary, threads, filters):
        log = self.logs / f"{binary.package}-{binary.label.replace(' ', '-')}.log"
        env = dict(self.environment(binary.package), CARGO_MANIFEST_DIR=binary.directory,
                   RUST_TEST_THREADS=str(threads))
        command = [binary.executable, *libtest_arguments(binary.package, filters)]
        return binary.package, binary.label, logged(command, log, binary.directory, env), log

    def targets(self):
        installed = subprocess.run(["rustup", "target", "list", "--installed"], cwd=self.repo, capture_output=True,
                                   text=True).stdout.split()
        for triple, (command, *rest) in TARGET_CHECKS.items():
            if triple in installed:
                self.cargo(triple, ["cargo", command, "--locked", "--target", triple, *rest])
            else:
                self.checks[triple] = "skipped"
                say(f"skip {triple}: target not installed (rustup target add {triple})")

    def pinned(self, moment):
        problem = unpinned(self.repo, self.workspace, self.sha)
        if problem:
            self.checks["pinned"] = "fail"
            say(f"FAIL {moment}: {problem}")
        return problem is None

    def admitted(self, packages):
        if gpu_suites_allowed(platform.system(), self.env):
            return packages
        for name in packages:
            if suite(name).gpu:
                self.checks[name] = "skipped"
                say(f"skip {name}: GPU suite; run it under tools/gpu-pick run test --")
        return [name for name in packages if not suite(name).gpu]

    def run(self, packages, filters, gates):
        say(f"checking {self.sha} in {self.repo}, logs in {self.logs}")
        packages = self.admitted(packages)
        say(f"suites render on {adapter_path(self.software)}, GPU suites on {adapter_path(self.env)}")
        if not self.pinned("cannot start") or gates and not self.cargo("clippy", CLIPPY):
            return None
        started = time.monotonic()
        binaries = []
        for name in packages:
            built = self.build(name)
            if built is None:
                return None
            binaries += built
        say(f"built {len(binaries)} test binaries ({time.monotonic() - started:.0f}s)")
        outcomes = [self.doc(name, filters) for name in packages
                    if not suite(name).lib and has_doc_tests(self.repo / self.workspace.dirs[name])]
        if gates:
            self.targets()
        if not self.pinned("tree changed during the build"):
            return None
        cpus = os.cpu_count() or 1
        configured = int(self.env.get("RUST_TEST_THREADS", cpus))
        threads = {gpu: thread_budget(cpus, len(binaries), thread_cap(gpu, self.on_software, configured))
                   for gpu in (False, True)}
        say(f"running {len(binaries)} test binaries at once, {threads[False]} test threads each for suites on "
            f"{adapter_path(self.software)}, {threads[True]} for GPU suites")
        started = time.monotonic()
        with ThreadPoolExecutor(max_workers=max(1, len(binaries))) as pool:
            outcomes += pool.map(lambda binary: self.test(binary, threads[suite(binary.package).gpu], filters),
                                 binaries)
        say(f"ran tests ({time.monotonic() - started:.0f}s)")
        results = {name: {"passed": 0, "failures": [], "logs": []} for name in packages}
        for name, label, status, log in outcomes:
            passed, failures = tally(log.read_text(errors="replace"), status, label)
            results[name]["passed"] += passed
            results[name]["failures"] += failures
            results[name]["logs"].append(str(log))
        return results if self.pinned("tree changed during the checks") else None

    def conclude(self, packages, filters, results, known, report):
        separated = separate(results or {}, known)
        for name, result in (results or {}).items():
            new, old = separated[name]
            say(f"{'FAIL' if new else 'known' if old else 'pass'} {name}: "
                f"{result['passed']} passed, {len(result['failures'])} failed")
            for failure in new:
                say(f"  NEW {failure}")
            for failure in old:
                say(f"  known on main {failure}")
        new_failures = {name: new for name, (new, _) in separated.items() if new}
        passed = results is not None and "fail" not in self.checks.values() and not new_failures
        destination = Path(report) if report else self.logs / "report.json"
        destination.write_text(json.dumps({
            "commit": self.sha, "host": socket.gethostname(), "packages": packages, "filters": filters,
            "checks": self.checks, "results": results, "new": new_failures, "passed": passed,
        }, indent=2) + "\n")
        elapsed = time.monotonic() - self.started
        say(f"{'PASSED' if passed else 'FAILED'} {self.sha} in {elapsed:.0f}s, report {destination}")
        return passed


def known_failures(path):
    if not path:
        return {}
    recorded = json.loads(Path(path).read_text())
    say(f"baseline {path} from {recorded['commit'][:10]} on {recorded['host']}")
    if recorded["host"] != socket.gethostname():
        say(f"warning: this host is {socket.gethostname()}; baselines are per machine")
    return recorded["failures"]


def choose(repo, workspace, sha, args):
    if args.packages:
        unknown = sorted(set(args.packages) - set(workspace.dirs))
        if unknown:
            raise SystemExit(f"not workspace packages: {', '.join(unknown)}")
        return args.packages
    if args.affected:
        base = git(repo, "merge-base", "origin/main", sha)
        return narrowed(workspace.affected(changed(repo, base, sha)), platform.system())
    return runnable(platform.system())


def worktree(path):
    return Path(git(Path(path or "."), "rev-parse", "--show-toplevel"))


def run_command(args):
    repo = worktree(args.worktree)
    sha = resolve(repo, args.ref)
    workspace = Workspace.load(repo)
    packages = choose(repo, workspace, sha, args)
    known = known_failures(args.baseline)
    gate = Gate(repo, workspace, sha)
    return 0 if gate.conclude(packages, args.filter, gate.run(packages, args.filter, True), known, args.report) else 1


def baseline_command(args):
    repo = worktree(args.worktree)
    sha = resolve(repo, args.ref)
    if git(repo, "rev-parse", "HEAD") != sha:
        raise SystemExit(f"{repo} is not at {sha}: git worktree add --detach PATH {sha}, then pass --worktree PATH")
    workspace = Workspace.load(repo)
    packages = choose(repo, workspace, sha, args)
    gate = Gate(repo, workspace, sha)
    results = gate.run(packages, args.filter, False)
    failures = {name: result["failures"] for name, result in (results or {}).items() if result["failures"]}
    if not gate.conclude(packages, args.filter, results, failures, args.report):
        return 1
    Path(args.out).write_text(json.dumps({"commit": sha, "host": socket.gethostname(), "packages": packages,
                                          "filters": args.filter, "failures": failures}, indent=2) + "\n")
    say(f"wrote {sum(map(len, failures.values()))} failing tests to {args.out}")
    return 0


def fetch(repo):
    try:
        subprocess.run(["git", "-C", str(repo), "fetch", "origin"], check=True, timeout=FETCH_SECONDS)
    except subprocess.TimeoutExpired:
        raise SystemExit(f"git fetch origin took longer than {FETCH_SECONDS}s")


def rerun_command(args, branch, since):
    options = [("--branch", branch), ("--since", since), ("--worktree", args.worktree),
               ("--baseline", args.baseline), ("--report", args.report)]
    return shlex.join(["python3", "tools/landing/check.py", "land",
                       *(argument for option in options if option[1] for argument in option)])


def rebase(repo, branch, rerun):
    result = subprocess.run(["git", "-C", str(repo), "rebase", "origin/main", branch], capture_output=True, text=True)
    if result.returncode == 0:
        return True
    conflicts = git(repo, "diff", "--name-only", "--diff-filter=U").splitlines()
    if not conflicts:
        say(f"rebase failed: {result.stderr.strip()}")
        return False
    say("rebase stopped on conflicts in:")
    for path in conflicts:
        say(f"  {path}")
    say(f"resolve them, run git rebase --continue, then run {rerun}")
    return False


def land_command(args):
    repo = worktree(args.worktree)
    branch = args.branch or git(repo, "symbolic-ref", "--short", "HEAD")
    known = known_failures(args.baseline)
    for attempt in range(LAND_ROUNDS):
        fetch(repo)
        main = resolve(repo, "origin/main")
        base = resolve(repo, args.since) if args.since and attempt == 0 else git(repo, "merge-base", main, branch)
        say(f"origin/main is {main[:10]}; rechecking {branch} against what arrived since {base[:10]}")
        if not rebase(repo, branch, rerun_command(args, branch, base)):
            return 1
        head = resolve(repo, branch)
        if head == main:
            say(f"{branch} has nothing to land")
            return 0
        workspace = Workspace.load(repo)
        packages = narrowed(workspace.shared(changed(repo, base, main), changed(repo, main, head)), platform.system())
        gate = Gate(repo, workspace, head)
        if not gate.conclude(packages, [], gate.run(packages, [], True), known, args.report):
            return 1
        fetch(repo)
        if resolve(repo, "origin/main") == main:
            say(f"ready to push: git push origin {head}:main")
            return 0
        say("origin/main moved during the checks")
    say(f"origin/main moved {LAND_ROUNDS} times during the checks; run land again")
    return 1


def main(argv):
    parser = argparse.ArgumentParser(description="Landing checks for Capy Canvas commits")
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run", help="check a commit")
    baseline = commands.add_parser("baseline", help="record which tests fail at a main commit on this machine")
    land = commands.add_parser("land", help="rebase onto origin/main and check what both sides changed")
    for command, ref in ((run, "HEAD"), (baseline, "origin/main")):
        command.add_argument("--ref", default=ref)
        selection = command.add_mutually_exclusive_group()
        selection.add_argument("--packages", nargs="+")
        selection.add_argument("--affected", action="store_true")
        command.add_argument("--filter", nargs="+", default=[])
    for command in (run, baseline, land):
        command.add_argument("--worktree")
        command.add_argument("--report")
    for command in (run, land):
        command.add_argument("--baseline")
    baseline.add_argument("--out", required=True)
    land.add_argument("--branch")
    land.add_argument("--since", help="the main commit the branch was last checked on")
    args = parser.parse_args(argv)
    return {"run": run_command, "baseline": baseline_command, "land": land_command}[args.command](args)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

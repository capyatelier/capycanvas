"""Launch the real bench application and retrieve its results."""
import csv
import hashlib
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import bench_builds
from bench_android import load_devices
from brush_bench_results import FILES, WEB_APP_ID, WEB_PROFILES, read_completion
from brush_bench_plan import APPLE_PRODUCTS, write_plan
from bench_fixtures import PHOTOS

ROOT = bench_builds.ROOT
DEVICE_TOOL = ROOT / "tools/devices/devices.py"
GPU_PICK = ROOT / "tools/gpu-pick"
BENCH_APP_ID = "art.capycanvas.bench"
BENCH_ACTIVITY = "art.capycanvas.gpu.GpuActivity"
BENCH_BUILD = "bench-build.json"
PLAN_EXTRA = "capy_bench_plan"
PLAN_ENV = "CAPY_BENCH_PLAN"
PLAN_FLAG = "--bench-plan"
OUT_FLAG = "--bench-out"
APPLE_RESULTS = "capy-bench"
INPUT_PARENT = "bench-inputs"
DONE_NAME = "done.json"
RESULTS_NAME = "results"
APP_IDS = {"windows": "CapyCanvas-Bench", "linux": "art.capycanvas.CapyCanvas.Bench", "web": WEB_APP_ID}
ARTIFACTS = {
    "android": "brush-bench.apk", "apple": "CapyCanvasBench.app", "macos": "CapyCanvasBench.app",
    "windows": "CapyCanvasBench.exe", "linux": "capycanvas-bench", "web": "site",
}


def artifact_digest(artifact):
    if artifact.is_file():
        return bench_builds.sha256(artifact)
    if not artifact.is_dir():
        raise ValueError(f"Missing bench artifact: {artifact}")
    digest = hashlib.sha256()
    for path in sorted(artifact.rglob("*")):
        if path.is_symlink():
            value = "link:" + os.readlink(path)
        elif path.is_file():
            value = "file:" + bench_builds.sha256(path)
        else:
            continue
        digest.update(path.relative_to(artifact).as_posix().encode() + b"\0" + value.encode() + b"\0")
    return digest.hexdigest()


def validate_build(build, artifact, platform):
    profiles = WEB_PROFILES if platform == "web" else ("release",)
    if build["profile"] not in profiles or not build["commit"]:
        raise ValueError(f"Bench build for {platform} must identify its optimized profile ({', '.join(profiles)}) and commit")
    if build["platform"] != platform:
        raise ValueError(f"Build is for {build['platform']}, plan is for {platform}")
    if artifact_digest(artifact) != build["sha256"]:
        raise ValueError(f"Build artifact hash mismatch: {artifact}")
    if platform in ("android", "apple", "macos"):
        private_app(build)
    elif platform in APP_IDS and build["app_id"] != APP_IDS[platform]:
        raise ValueError(f"Bench identity must be {APP_IDS[platform]}")
    if platform == "android":
        if build["activity"] != BENCH_ACTIVITY:
            raise ValueError(f"Unexpected bench Android activity: {build['activity']}")
        verify_apk(artifact, build["app_id"])
    elif platform == "web" and not (artifact / "index.html").is_file():
        raise ValueError("Web bench site has no index.html")
    elif platform in ("apple", "macos"):
        plist = artifact / ("Contents/Info.plist" if platform == "macos" else "Info.plist")
        identity = plistlib.loads(plist.read_bytes())["CFBundleIdentifier"]
        if identity != build["app_id"]:
            raise ValueError(f"Bundle identity {identity} differs from build receipt")


def create_build_receipt(directory, platform, artifact, commit, profile, app_id=None):
    directory = Path(directory).resolve()
    artifact = (directory / (artifact or ARTIFACTS[platform])).resolve()
    if artifact == directory or not artifact.is_relative_to(directory):
        raise ValueError("The bench artifact must be inside its build directory")
    build = {"commit": commit, "profile": profile, "artifact": artifact.relative_to(directory).as_posix(),
             "app_id": app_id or APP_IDS.get(platform, BENCH_APP_ID),
             "activity": BENCH_ACTIVITY if platform == "android" else None,
             "sha256": artifact_digest(artifact), "platform": platform}
    validate_build(build, artifact, platform)
    path = directory / BENCH_BUILD
    path.write_text(json.dumps(build, indent=2) + "\n")
    return path


def build_receipt(directory, platform):
    directory = Path(directory).resolve()
    receipt = directory / BENCH_BUILD
    if not receipt.is_file():
        raise ValueError(f"Missing {receipt}: record the bench artifact with brush_bench.py build")
    build = json.loads(receipt.read_text())
    required = {"commit", "profile", "artifact", "app_id", "activity", "sha256", "platform"}
    if missing := required - build.keys():
        raise ValueError(f"{receipt} missing {', '.join(sorted(missing))}")
    artifact = directory / build["artifact"]
    validate_build(build, artifact, platform)
    build["artifact"] = str(artifact)
    return build


def verify_apk(artifact, expected):
    sdk = Path(os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT") or Path.home() / "Android/Sdk")
    aapt = shutil.which("aapt") or next(iter(sorted(sdk.glob("build-tools/*/aapt"), reverse=True)), None)
    if not aapt:
        raise ValueError("Android SDK aapt is required to verify the private APK before install")
    output = command([aapt, "dump", "badging", artifact], capture=True).stdout
    identity = re.search(r"^package: name='([^']+)'", output, re.M)
    if not identity or identity[1] != expected:
        raise ValueError("APK application ID differs from build receipt")
    if not re.search(r"^application-debuggable\s*$", output, re.M):
        raise ValueError("Android bench APK must be debuggable for run-as; build the bench debug variant with the release Rust profile")


def private_app(build):
    app_id = build["app_id"]
    if app_id != BENCH_APP_ID:
        raise ValueError(f"Build must use the dedicated bench application ID {BENCH_APP_ID}, got {app_id}")
    return app_id


def total_duration(plan):
    return sum((run["duration_ms"] / 1000 + 5) * run["repeats"] for run in plan["runs"])


def timeout_for(plan):
    return max(120, 600 + 2 * total_duration(plan))


def completed_file(text):
    try:
        return isinstance(json.loads(text), dict)
    except json.JSONDecodeError:
        return False


def poll_done(read_done, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if completed_file(read_done()):
            return
        time.sleep(3)
    raise TimeoutError("Bench did not write done.json")


def source_photo(plan, photo_dir=PHOTOS):
    document = plan["document"]
    if document["kind"] == "blank":
        return None
    path = Path(document["path"])
    photo = path if path.is_absolute() else Path(photo_dir) / path
    if not photo.is_file():
        raise ValueError(f"Missing tier photo {photo}; supply --photo-dir")
    if document.get("sha256") and bench_builds.sha256(photo) != document["sha256"]:
        raise ValueError(f"Tier photo differs from the plan digest: {photo}")
    return photo.resolve()


def effective_plan(plan, path, out):
    effective = dict(plan, document=dict(plan["document"], path=str(path))) if path else plan
    return write_plan(out.parent / "effective-plan.json", effective)


def safe_name(plan):
    name = plan["run_id"]
    if not name or not all(char.isalnum() or char in "-_" for char in name):
        raise ValueError(f"Unsafe bench plan name: {name}")
    return name


def command(args, *, capture=False, check=True, timeout=None, env=None):
    return subprocess.run([str(arg) for arg in args], check=check, text=True, capture_output=capture,
                          timeout=timeout, env=env)


def verify_android_hashes(run_as, files):
    output = command([*run_as, "sha256sum", *files], capture=True, timeout=120).stdout
    actual = [line.split()[0] for line in output.splitlines() if line.strip()]
    if actual != [bench_builds.sha256(local) for local in files.values()]:
        raise ValueError(f"Android transfer hash mismatch: {', '.join(files)}")


def pull_android_results(adb, app_id, name, out):
    out.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryFile(dir=out.parent) as archive:
        subprocess.run([str(adb), "exec-out", "run-as", app_id, "tar", "-c", "-C", "files/bench/results", name],
                       stdout=archive, check=True, timeout=600)
        archive.seek(0)
        subprocess.run(["tar", "-x", "-f", "-", "-C", str(out), "--strip-components=1"],
                       stdin=archive, check=True, timeout=600)


def android(plan_path, plan, build, out, timeout):
    if not os.environ.get("ANDROID_SERIAL"):
        raise ValueError("Android launch must run inside devices.py run")
    app_id = private_app(build)
    adb = load_devices().adb()
    name = safe_name(plan)
    if name == "results":
        raise ValueError("Android bench run ID results is reserved for the results directory")
    run_as = [adb, "shell", "run-as", app_id]
    staging_parent = "/data/local/tmp/capy-bench"
    staging = f"{staging_parent}/{name}"
    remote_input = f"files/bench/{name}"
    remote_out = f"files/bench/results/{name}"
    photo = source_photo(plan)
    command([adb, "install", "-r", build["artifact"]], timeout=300)
    package = command([adb, "shell", "dumpsys", "package", app_id], capture=True, check=False, timeout=30)
    if package.returncode or not re.search(r"\bDEBUGGABLE\b", package.stdout):
        raise ValueError(f"Installed Android bench package {app_id} is not debuggable; run-as requires assembleDebug with -PcapyBench -PcapyRustProfile=release")
    cleared = command([adb, "shell", "pm", "clear", app_id], capture=True, timeout=120)
    if cleared.stdout.strip() != "Success":
        raise RuntimeError(f"Could not clear private Android bench data: {cleared.stdout.strip()} {cleared.stderr.strip()}")
    staged = effective_plan(plan, "fixture.jpg" if photo else None, out)
    inputs = {"plan.json": staged}
    if photo:
        inputs["fixture.jpg"] = photo

    def read_done():
        done = f"{remote_out}/{DONE_NAME}"
        if command([*run_as, "test", "-f", done], check=False, timeout=30).returncode == 0:
            return command([*run_as, "cat", done], capture=True, timeout=30).stdout
        if not command([adb, "shell", "pidof", app_id], capture=True, check=False, timeout=30).stdout.strip():
            raise RuntimeError("Bench application exited before writing done.json")
        return ""

    try:
        command([*run_as, "test", "!", "-e", remote_out])
        command([*run_as, "mkdir", "-p", "files/bench"])
        command([*run_as, "mkdir", remote_input])
        command([adb, "shell", "mkdir", "-p", staging_parent])
        command([adb, "shell", "mkdir", staging])
        try:
            command([adb, "shell", "chmod", "0755", staging])
            temporary = [f"{staging}/{filename}" for filename in inputs]
            for local, dest in zip(inputs.values(), temporary):
                command([adb, "push", local, dest], timeout=600)
            command([adb, "shell", "chmod", "0644", *temporary])
            command([*run_as, "cp", *temporary, remote_input], timeout=120)
            verify_android_hashes(run_as, {f"{remote_input}/{filename}": local for filename, local in inputs.items()})
        finally:
            command([adb, "shell", "rm", "-rf", staging], timeout=30)

        launched = command([adb, "shell", "am", "start", "-W", "-n", f"{app_id}/{build['activity']}",
                            "--es", PLAN_EXTRA, f"{name}/plan.json"], capture=True, timeout=120)
        (out.parent / "launch.log").write_text(launched.stdout + launched.stderr)
        if "Error:" in launched.stdout or "Status: ok" not in launched.stdout:
            raise RuntimeError(f"Bench activity failed to start; see {out.parent / 'launch.log'}")
        try:
            poll_done(read_done, timeout)
        finally:
            if command([*run_as, "test", "-d", remote_out], check=False, timeout=30).returncode == 0:
                pull_android_results(adb, app_id, name, out)
        verify_results(out, plan, build)
        verify_android_hashes(run_as, {f"{remote_out}/{filename}": out / filename for filename in FILES})
        command([*run_as, "rm", "-rf", remote_input, remote_out], timeout=30)
    finally:
        command([adb, "shell", "am", "force-stop", app_id], check=False, timeout=30)


def resolve_apple_device(plan, requested):
    allowed = APPLE_PRODUCTS[plan["target_device"]]
    devices = [device for device in load_devices().attached("apple", include_phones=True)
               if device.model in allowed and (requested is None or device.serial == requested)]
    if len(devices) != 1:
        raise ValueError(f"Expected one paired {plan['target_device']} device matching the plan; use its verified serial")
    return devices[0].serial


def apple(plan_path, plan, build, out, timeout):
    identifier = os.environ.get("CAPY_APPLE_DEVICE_ID")
    if not identifier:
        raise ValueError("Apple launch must run inside devices.py run")
    model = os.environ.get("CAPY_APPLE_DEVICE_MODEL")
    if model not in APPLE_PRODUCTS[plan["target_device"]]:
        raise ValueError(f"Reserved Apple model {model!r} differs from {plan['target_device']}")
    (out.parent / "apple-device.json").write_text(json.dumps({"device": plan["target_device"], "model": model,
                                                              "serial": identifier}, indent=2) + "\n")
    app_id = private_app(build)
    ctl = ["xcrun", "devicectl", "device"]
    domain = ["--device", identifier, "--domain-type", "appDataContainer", "--domain-identifier", app_id]
    name = safe_name(plan)
    remote_input = f"Documents/{INPUT_PARENT}/{name}"
    remote_plan = f"{remote_input}/plan.json"
    remote_out = f"Documents/{APPLE_RESULTS}/{name}"
    photo = source_photo(plan)
    with tempfile.TemporaryDirectory(dir=out.parent) as scratch:
        installed = Path(scratch) / "apps.json"
        command([*ctl, "info", "apps", "--device", identifier, "--json-output", installed], timeout=60)
        apps = json.loads(installed.read_text())["result"]["apps"]
        if any(app["bundleIdentifier"] == app_id for app in apps):
            command([*ctl, "uninstall", "app", "--device", identifier, app_id], timeout=120)
    command([*ctl, "install", "app", "--device", identifier, build["artifact"]], timeout=300)
    remote_photo = None
    if photo:
        remote_photo = f"{remote_input}/{photo.name}"
        command([*ctl, "copy", "to", *domain, "--source", photo, "--destination", remote_photo], timeout=600)
    staged = effective_plan(plan, photo.name if photo else None, out)
    command([*ctl, "copy", "to", *domain, "--source", staged, "--destination", remote_plan], timeout=120)
    launch_json = out.parent / "launch.json"
    launched = command([*ctl, "process", "launch", "--device", identifier, "--terminate-existing",
                        "--json-output", launch_json,
                        "--environment-variables", json.dumps({PLAN_ENV: f"{INPUT_PARENT}/{name}/plan.json"}), app_id], capture=True, timeout=120)
    (out.parent / "launch.log").write_text(launched.stdout + launched.stderr)
    done_copy = out.parent / "done-poll.json"

    def read_done():
        done_copy.unlink(missing_ok=True)
        proc = command([*ctl, "copy", "from", *domain, "--source", remote_out + "/" + DONE_NAME,
                        "--destination", done_copy], check=False, capture=True, timeout=60)
        return done_copy.read_text() if proc.returncode == 0 and done_copy.is_file() else ""

    try:
        try:
            poll_done(read_done, timeout)
        finally:
            command([*ctl, "copy", "from", *domain, "--source", remote_out, "--destination", out], check=False, timeout=600)
        verify_results(out, plan, build)
    finally:
        done_copy.unlink(missing_ok=True)
        if launch_json.is_file():
            info = json.loads(launch_json.read_text()).get("result", {})
            pid = info.get("process", {}).get("processIdentifier") or info.get("processIdentifier")
            if isinstance(pid, int) and pid > 0:
                command([*ctl, "process", "terminate", "--device", identifier, "--pid", pid], check=False, timeout=60)


def desktop_process(argv, env, produced, out, plan, build, timeout):
    with (out.parent / "launch.log").open("w") as log:
        process = subprocess.Popen([str(arg) for arg in argv], stdout=log, stderr=subprocess.STDOUT, env=env)
        done = produced / DONE_NAME

        def read_done():
            if done.is_file():
                return done.read_text()
            if process.poll() is not None:
                raise RuntimeError(f"Bench exited ({process.returncode}) before writing done.json")
            return ""

        try:
            poll_done(read_done, timeout)
        finally:
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            if produced != out and produced.is_dir():
                shutil.copytree(produced, out)
    verify_results(out, plan, build)


def desktop_environment(home):
    (home / "Documents").mkdir()
    env = dict(os.environ, HOME=str(home), CAPY_STORAGE_DIR=str(home / "storage"),
               XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / "cache"),
               XDG_DATA_HOME=str(home / "data"), XDG_STATE_HOME=str(home / "state"))
    if sys.platform == "win32":
        env.update(USERPROFILE=str(home), APPDATA=str(home / "AppData/Roaming"),
                   LOCALAPPDATA=str(home / "AppData/Local"))
    elif sys.platform == "darwin":
        env["CFFIXED_USER_HOME"] = str(home)
    env.pop("CAPY_GPU_ALLOW_DISPLAY", None)
    return env


def native(plan_path, plan, build, out, timeout):
    platform = plan["platform"]
    artifact = Path(build["artifact"])
    if platform == "windows" and sys.platform != "win32":
        raise ValueError("Run the Windows bench on the Windows device")
    if platform == "linux" and sys.platform != "linux":
        raise ValueError("Run the Linux bench on a Linux host")
    staged = effective_plan(plan, source_photo(plan), out)
    argv = [artifact, PLAN_FLAG, staged, OUT_FLAG, out]
    if platform == "linux":
        argv = [GPU_PICK, "run", "bench", "--", *argv]
    with tempfile.TemporaryDirectory(prefix="bench-home-", dir=out.parent) as scratch:
        desktop_process(argv, desktop_environment(Path(scratch)), out, out, plan, build, timeout)


def windows(plan_path, plan, build, out, timeout):
    native(plan_path, plan, build, out, timeout)


def linux(plan_path, plan, build, out, timeout):
    native(plan_path, plan, build, out, timeout)


def macos(plan_path, plan, build, out, timeout):
    if sys.platform != "darwin":
        raise ValueError("Run the macOS bench on the Mac mini")
    private_app(build)
    artifact = Path(build["artifact"])
    executable = plistlib.loads((artifact / "Contents/Info.plist").read_bytes())["CFBundleExecutable"]
    staged = effective_plan(plan, source_photo(plan), out)
    with tempfile.TemporaryDirectory(prefix="bench-home-", dir=out.parent) as scratch:
        home = Path(scratch)
        env = desktop_environment(home)
        env[PLAN_ENV] = str(staged)
        produced = home / "Documents" / APPLE_RESULTS / safe_name(plan)
        desktop_process([artifact / "Contents/MacOS" / executable], env, produced, out, plan, build, timeout)


def web(plan_path, plan, build, out, timeout):
    android_host = device_platform(plan) == "android"
    if android_host and not os.environ.get("ANDROID_SERIAL"):
        raise ValueError("Android Chrome launch must run inside devices.py run")
    if plan["target_device"] == "mac_mini" and sys.platform != "darwin":
        raise ValueError("Run this Chrome plan on the Mac mini")
    if plan["target_device"] == "windows_laptop" and sys.platform != "win32":
        raise ValueError("Run this Chrome plan on the Windows laptop")
    argv = [shutil.which("node") or "node", Path(__file__).with_name("brush-bench-web.mjs"),
            "--site", build["artifact"], "--plan", plan_path, "--output", out, "--timeout", str(int(timeout * 1000))]
    photo = source_photo(plan)
    if photo:
        argv += ["--photo", photo]
    env = dict(os.environ)
    functional = plan["device"] == "chrome_linux"
    if not functional:
        env.pop("CAPY_GPU_ALLOW_DISPLAY", None)
    if android_host:
        argv += ["--adb", load_devices().adb()]
    elif sys.platform == "linux" and not (env.get("CAPY_GPU_LOCKED") and env["CAPY_GPU_LOCKED"] == env.get("CAPY_BENCH_GPU")):
        argv = [GPU_PICK, "run", "test" if functional else "bench", "--", *argv]
    command(argv, timeout=timeout + 120, env=env)
    verify_results(out, plan, build)


LAUNCH = {"android": android, "apple": apple, "macos": macos, "windows": windows, "linux": linux, "web": web}


def device_platform(plan):
    if plan["platform"] in ("android", "apple"):
        return plan["platform"]
    if plan["platform"] == "web" and plan["target_device"] in ("tcl", "movinkpad11", "movinkpad14"):
        return "android"
    return None


def device_command(platform, owner):
    argv = [sys.executable, DEVICE_TOOL, "--owner", owner, "--platform", platform]
    if platform == "apple":
        argv += ["--include-phones"]
    return argv


def launch_plan(plan, plan_path, build_dir, out, owner, device_id=None):
    platform = device_platform(plan)
    if platform:
        argv = device_command(platform, owner) + ["run", device_id or plan["target_device"], "--", sys.executable,
                                                 Path(__file__).with_name("brush_bench.py"), "_launch",
                                                 str(plan_path), str(build_dir), str(out)]
        command(argv)
    else:
        build = build_receipt(build_dir, plan["platform"])
        LAUNCH[plan["platform"]](plan_path, plan, build, out, timeout_for(plan))


def revision_matches(actual, expected):
    return isinstance(actual, str) and isinstance(expected, str) and bool(re.fullmatch(r"[0-9a-f]{9,40}", actual)) and expected.startswith(actual)


def verify_results(out, plan, build):
    done = read_completion(out) if (out / DONE_NAME).is_file() else None
    missing = [name for name in FILES if not (out / name).is_file()]
    if missing:
        raise ValueError(f"Incomplete results in {out}: missing {', '.join(missing)}")
    meta = json.loads((out / "meta.json").read_text())
    actual = meta["build"]
    if (not revision_matches(actual["commit"], build["commit"]) or actual["profile"] != build["profile"]
            or actual["app_id"] != build["app_id"] or "bench" not in actual.get("features", [])):
        raise ValueError(f"Build identity in {out} differs from receipt")
    staged = out.parent / "effective-plan.json"
    expected_plan = json.loads(staged.read_text()) if staged.is_file() else plan
    if meta["plan"] != expected_plan:
        raise ValueError(f"Plan echo in {out} differs from launched plan")
    if done["run_id"] != expected_plan["run_id"]:
        raise ValueError("Completion receipt belongs to a different plan run")
    if not staged.is_file() or done["plan_sha256"] != bench_builds.sha256(staged):
        raise ValueError("Completion receipt plan hash differs from staged plan")
    identity = done["build"]
    if not revision_matches(identity.get("commit") if isinstance(identity, dict) else identity, build["commit"]):
        raise ValueError("Completion receipt build differs from staged build")
    if done["valid"] and done["runs"] != len(expected_plan["runs"]):
        raise ValueError("Completion receipt run count differs from staged plan")
    for file, count in (("frames.csv", "frames"), ("samples.csv", "samples")):
        with (out / file).open(newline="") as stream:
            if sum(1 for _ in csv.DictReader(stream)) != done[count]:
                raise ValueError(f"{file} row count differs from completion receipt")

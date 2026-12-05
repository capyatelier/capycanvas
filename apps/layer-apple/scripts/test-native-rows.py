#!/usr/bin/env python3
"""Check UIKit row scrolling and shared contacts without building Rust."""
import argparse
import json
import os
from pathlib import Path
import plistlib
import subprocess
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--simulator", help="Booted iPad simulator UUID; required if several are booted")
    parser.add_argument("--fixture", choices=["rows", "scenes", "scroll", "sheets", "chrome", "tools"], default="rows",
                        help="Row scrolling, scene cancellation, scroll observation, fitted sheets, chrome contacts or tool activation")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[3]
    apple = root / "apps/layer-apple"
    token = uuid.uuid4().hex
    output = root / "artifacts/apple-native-rows" / token
    output.mkdir(parents=True)
    env = dict(os.environ)
    env.setdefault("DEVELOPER_DIR", "/Applications/Xcode.app/Contents/Developer")

    def run(name, command, *, check=True, timeout=None):
        with (output / (name + ".log")).open("w") as log:
            result = subprocess.run(command, cwd=root, env=env, stdout=log,
                                    stderr=subprocess.STDOUT, timeout=timeout)
        if check and result.returncode:
            raise RuntimeError(f"{name} failed; inspect {output / (name + '.log')}")
        return (output / (name + ".log")).read_text()

    devices = json.loads(run("destinations", ["xcrun", "simctl", "list", "devices", "available", "--json"]))
    candidates = [d for group in devices["devices"].values() for d in group
                  if d.get("isAvailable") and d["state"] == "Booted" and "iPad" in d.get("deviceTypeIdentifier", d["name"])
                  and (args.simulator is None or d["udid"] == args.simulator)]
    if len(candidates) != 1:
        parser.error("Boot one iPad simulator in Xcode, or select a booted iPad with --simulator")
    destination = candidates[0]["udid"]
    sdk = run("sdk", ["xcrun", "--sdk", "iphonesimulator", "--show-sdk-path"]).strip()
    env["SDKROOT"] = sdk
    app = output / "RowChecks.app"
    app.mkdir()
    fixture, marker = {
        "rows": ("native-row-menus.swift", "PASS: native row sessions"),
        "scenes": ("reorder-scene-lifecycle.swift", "PASS: native reorder scenes"),
        "scroll": ("scroll-observation.swift", "PASS: native scroll observation"),
        "sheets": ("fitted-sheet-sizing.swift", "PASS: fitted sheet sizing"),
        "chrome": ("chrome-contact.swift", "PASS: chrome contacts"),
        "tools": ("tool-activation.swift", "PASS: tool activation"),
    }[args.fixture]
    sources = ["Shared/Bridge/JSON.swift", "Shared/Bridge/ReorderContact.swift",
               "Shared/Bridge/NativeReorderModel.swift", "Shared/Bridge/AppleContextMenu.swift",
               "Shared/Bridge/AppleContextMenuRequest.swift",
               "Shared/Editor/WorkspaceRowInteraction.swift",
               "Shared/Bridge/ColorTouchSurface.swift", "iOS/Platform/ColorTouchInput.swift",
               "iOS/Platform/NativeReorderInput.swift",
               "tests/" + fixture]
    if args.fixture == "scroll":
        sources = ["Shared/Bridge/NativeInputGate.swift", "Shared/Editor/EditorScrollView.swift", "iOS/Platform/NativeScrollObservation.swift",
                   "iOS/Platform/NativePenScroll.swift", "tests/" + fixture]
    if args.fixture == "chrome":
        sources = ["iOS/Platform/ChromeContact.swift", "Shared/Bridge/ColorTouchSurface.swift",
                   "iOS/Platform/ColorTouchInput.swift", "tests/" + fixture]
    if args.fixture == "tools":
        sources = ["Shared/Bridge/JSON.swift", "Shared/Editor/ToolActivation.swift", "tests/" + fixture]
    if args.fixture == "sheets":
        sources = [str(path.relative_to(apple)) for folder in [apple / "Shared", apple / "iOS"]
                   for path in sorted(folder.rglob("*.swift"))
                   if "Tests" not in path.parts and path.name != "CapyCanvasApp.swift"] + ["tests/support/editor-store.swift", "tests/" + fixture]
    minimum = "17.5" if args.fixture in ("scroll", "sheets") else "18.0"
    run("compile", ["xcrun", "--sdk", "iphonesimulator", "swiftc", "-parse-as-library",
                    "-sdk", sdk, "-target", f"arm64-apple-ios{minimum}-simulator",
                    *(["-swift-version", "5", "-disable-sandbox"] if args.fixture in ("scroll", "sheets") else []),
                    *(["-D", "DEBUG", "-whole-module-optimization", "-import-objc-header", str(apple / "native/include/CapyApple.h"),
                       "-L", str(root / "target/ios-17.5/aarch64-apple-ios-sim/debug"), "-llayer_apple", "-lsqlite3", "-lc++",
                       "-framework", "Metal", "-framework", "QuartzCore", "-framework", "Security"] if args.fixture == "sheets" else []),
                    *[str(apple / name) for name in sources], "-o", str(app / "RowChecks")])
    bundle = "art.capycanvas.tests.rowcallbacks.run" + token
    info = {
        "CFBundleIdentifier": bundle, "CFBundleExecutable": "RowChecks",
        "CFBundleName": "Row Callback Checks", "CFBundlePackageType": "APPL",
        "CFBundleVersion": "1", "CFBundleShortVersionString": "1.0",
        "MinimumOSVersion": minimum, "UIDeviceFamily": [2], "LSRequiresIPhoneOS": True,
    }
    if args.fixture in ("scenes", "sheets", "chrome", "tools"):
        info["UIApplicationSceneManifest"] = {
            "UIApplicationSupportsMultipleScenes": True,
            "UISceneConfigurations": {"UIWindowSceneSessionRoleApplication": [
                {"UISceneConfigurationName": "Reorder lifecycle"}]},
        }
        info["UILaunchScreen"] = {}
    (app / "Info.plist").write_bytes(plistlib.dumps(info))
    run("sign", ["codesign", "--force", "--sign", "-", str(app)])
    installed = False
    try:
        run("install", ["xcrun", "simctl", "install", destination, str(app)])
        installed = True
        result = run("run", ["xcrun", "simctl", "launch", "--console", destination, bundle], timeout=60)
        # simctl can return zero after the app aborts on a failed assertion.
        # Require the marker emitted only after every callback check completes.
        if marker not in result or "Precondition failed" in result:
            raise RuntimeError(f"Callback checks failed; inspect {output / 'run.log'}")
        print(marker)
    finally:
        if installed:
            run("terminate", ["xcrun", "simctl", "terminate", destination, bundle], check=False)
            run("uninstall", ["xcrun", "simctl", "uninstall", destination, bundle])
    print(f"Local evidence: {output.relative_to(root)}")


if __name__ == "__main__":
    main()

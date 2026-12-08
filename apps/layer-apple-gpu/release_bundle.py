#!/usr/bin/env python3
import datetime
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

APP = Path(__file__).resolve().parent
ROOT = APP.parents[1]
SWIFTUI = ROOT / "apps/layer-apple"
sys.path.insert(0, str(ROOT / "tools/build"))
sys.path.insert(0, str(SWIFTUI / "scripts"))
from app_names import write_names
from icon_assets import write_mac_app_icon

NAME = "Capy Canvas"
CATALOG_INFO = {"info": {"version": 1, "author": "xcode"}}
IOS = {"released": "17.5", "sdk": "iphoneos", "platform": "iPhoneOS", "minimum": "MinimumOSVersion", "devices": ["iphone", "ipad"]}
MAC = {"released": "15.0", "sdk": "macosx", "platform": "MacOSX", "minimum": "LSMinimumSystemVersion", "devices": ["mac"]}
PLATFORMS = {"ipad": IOS, "mac": MAC, "mac-store": MAC}


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()


def build_number(version):
    major, minor, patch = (int(part) for part in re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", version).groups())
    return str(major * 1_000_000 + minor * 1_000 + patch)


def toolchain(sdk):
    xcode = re.search(r"Xcode (\d+)\.(\d+)(?:\.(\d+))?\s+Build version (\S+)", output("xcodebuild", "-version"))
    sdk_version = output("xcrun", "--sdk", sdk, "--show-sdk-version")
    sdk_build = output("xcrun", "--sdk", sdk, "--show-sdk-build-version")
    return {
        "BuildMachineOSBuild": output("sw_vers", "-buildVersion"),
        "DTCompiler": "com.apple.compilers.llvm.clang.1_0",
        "DTPlatformBuild": sdk_build,
        "DTPlatformName": sdk,
        "DTPlatformVersion": sdk_version,
        "DTSDKBuild": sdk_build,
        "DTSDKName": sdk + sdk_version,
        "DTXcode": f"{int(xcode[1]):02d}{int(xcode[2])}{int(xcode[3] or 0)}",
        "DTXcodeBuild": xcode[4],
    }


def compile_icon(spec, resources, deployment):
    source = SWIFTUI / "iOS/AppIcon.png"
    with tempfile.TemporaryDirectory() as work:
        catalog = Path(work) / "Assets.xcassets"
        icon = catalog / "AppIcon.appiconset"
        icon.mkdir(parents=True)
        (catalog / "Contents.json").write_text(json.dumps(CATALOG_INFO))
        if spec is MAC:
            contents = write_mac_app_icon(source, icon)
        else:
            shutil.copy2(source, icon / source.name)
            contents = {"images": [{"filename": source.name, "idiom": "universal", "platform": "ios", "size": "1024x1024"}]} | CATALOG_INFO
        (icon / "Contents.json").write_text(json.dumps(contents))
        partial = Path(work) / "AppIcon.plist"
        devices = [argument for device in spec["devices"] for argument in ("--target-device", device)]
        subprocess.run(["xcrun", "actool", str(catalog), "--compile", str(resources), "--platform", spec["sdk"],
                        "--minimum-deployment-target", deployment, "--app-icon", "AppIcon",
                        "--output-partial-info-plist", str(partial), *devices,
                        "--errors", "--warnings", "--notices", "--output-format", "human-readable-text"], check=True)
        return plistlib.loads(partial.read_bytes())


def bundle(platform, archive, version):
    spec = PLATFORMS[platform]
    app = archive / "Products/Applications" / f"{NAME}.app"
    contents = app if spec is IOS else app / "Contents"
    resources = app if spec is IOS else contents / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    info = plistlib.loads((contents / "Info.plist").read_bytes()) | {spec["minimum"]: spec["released"]}
    info |= compile_icon(spec, resources, spec["released"])
    write_names("apple", resources)
    shutil.copy2(APP / "PrivacyInfo.xcprivacy", resources / "PrivacyInfo.xcprivacy")
    licenses = resources / "licenses"
    licenses.mkdir(exist_ok=True)
    for name in ["LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "BRANDING.md", "THIRD_PARTY_NOTICES.md"]:
        shutil.copy2(ROOT / name, licenses / name)
    build = build_number(version)
    info |= toolchain(spec["sdk"]) | {
        "CFBundleDisplayName": NAME,
        "CFBundleName": NAME,
        "CFBundleShortVersionString": version,
        "CFBundleSupportedPlatforms": [spec["platform"]],
        "CFBundleVersion": build,
        "ITSAppUsesNonExemptEncryption": False,
    }
    if spec is MAC:
        info["LSApplicationCategoryType"] = "public.app-category.graphics-design"
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    properties = {
        "ApplicationPath": f"Applications/{NAME}.app",
        "Architectures": ["arm64"],
        "CFBundleIdentifier": info["CFBundleIdentifier"],
        "CFBundleShortVersionString": version,
        "CFBundleVersion": build,
    }
    if os.environ.get("CAPY_APPLE_TEAM"):
        properties["Team"] = os.environ["CAPY_APPLE_TEAM"]
    (archive / "Info.plist").write_bytes(plistlib.dumps({
        "ApplicationProperties": properties,
        "ArchiveVersion": 2,
        "CreationDate": datetime.datetime.now(datetime.UTC).replace(tzinfo=None, microsecond=0),
        "Name": NAME,
        "SchemeName": NAME,
    }))


if __name__ == "__main__":
    if sys.argv[1:2] == ["minimum"] and len(sys.argv) == 3:
        print(PLATFORMS[sys.argv[2]]["released"])
    elif sys.argv[1:2] == ["bundle"] and len(sys.argv) == 5:
        bundle(sys.argv[2], Path(sys.argv[3]), sys.argv[4])
    else:
        sys.exit("Usage: release_bundle.py minimum PLATFORM | bundle PLATFORM ARCHIVE VERSION")

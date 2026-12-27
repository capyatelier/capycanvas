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
sys.path.insert(0, str(ROOT / "tools/build"))
from app_names import write_names
from build_number import build_number as compute_build_number, parse as parse_version
from icon_assets import write_mac_app_icon

RELEASE = {"name": "Capy Canvas", "identifier": "art.capycanvas.CapyCanvas"}
BETA = {"name": "Capy Canvas Beta", "identifier": "art.capycanvas.CapyCanvas.Beta"}
CATALOG_INFO = {"info": {"version": 1, "author": "xcode"}}
IOS = {"released": "17.5", "sdk": "iphoneos", "platform": "iPhoneOS", "minimum": "MinimumOSVersion", "devices": ["iphone", "ipad"]}
MAC = {"released": "15.0", "sdk": "macosx", "platform": "MacOSX", "minimum": "LSMinimumSystemVersion", "devices": ["mac"]}
PLATFORMS = {"ipad": IOS, "mac": MAC, "mac-store": MAC}


def identity(platform, version):
    return BETA if platform == "mac" and parse_version(version).beta is not None else RELEASE


def open_with_only(info):
    for document in info["CFBundleDocumentTypes"]:
        document["LSHandlerRank"] = "Alternate"
    info["UTImportedTypeDeclarations"] = info.pop("UTExportedTypeDeclarations") + info["UTImportedTypeDeclarations"]


def output(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()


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
    source = APP / "iOS/AppIcon.png"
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
    app_identity = identity(platform, version)
    name = app_identity["name"]
    app = archive / "Products/Applications" / f"{name}.app"
    contents = app if spec is IOS else app / "Contents"
    resources = app if spec is IOS else contents / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    info = plistlib.loads((contents / "Info.plist").read_bytes()) | {spec["minimum"]: spec["released"]}
    info |= compile_icon(spec, resources, spec["released"])
    write_names("apple", resources, None if app_identity is RELEASE else name)
    shutil.copy2(APP / "PrivacyInfo.xcprivacy", resources / "PrivacyInfo.xcprivacy")
    licenses = resources / "licenses"
    licenses.mkdir(exist_ok=True)
    for notice in ["LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "BRANDING.md", "THIRD_PARTY_NOTICES.md"]:
        shutil.copy2(ROOT / notice, licenses / notice)
    parsed = parse_version(version)
    short_version = parsed.base
    build = str(compute_build_number(version))
    info |= toolchain(spec["sdk"]) | {
        "CFBundleDisplayName": name,
        "CFBundleName": name,
        "CFBundleShortVersionString": short_version,
        "CFBundleSupportedPlatforms": [spec["platform"]],
        "CFBundleVersion": build,
        "ITSAppUsesNonExemptEncryption": False,
    }
    if app_identity is BETA:
        open_with_only(info)
    if spec is MAC:
        info["LSApplicationCategoryType"] = "public.app-category.graphics-design"
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    properties = {
        "ApplicationPath": f"Applications/{name}.app",
        "Architectures": ["arm64"],
        "CFBundleIdentifier": info["CFBundleIdentifier"],
        "CFBundleShortVersionString": short_version,
        "CFBundleVersion": build,
    }
    if os.environ.get("CAPY_APPLE_TEAM"):
        properties["Team"] = os.environ["CAPY_APPLE_TEAM"]
    (archive / "Info.plist").write_bytes(plistlib.dumps({
        "ApplicationProperties": properties,
        "ArchiveVersion": 2,
        "CreationDate": datetime.datetime.now(datetime.UTC).replace(tzinfo=None, microsecond=0),
        "Name": name,
        "SchemeName": name,
    }))


if __name__ == "__main__":
    if sys.argv[1:2] == ["minimum"] and len(sys.argv) == 3:
        print(PLATFORMS[sys.argv[2]]["released"])
    elif sys.argv[1:2] in (["name"], ["identifier"]) and len(sys.argv) == 4:
        print(identity(sys.argv[2], sys.argv[3])[sys.argv[1]])
    elif sys.argv[1:2] == ["bundle"] and len(sys.argv) == 5:
        bundle(sys.argv[2], Path(sys.argv[3]), sys.argv[4])
    else:
        sys.exit("Usage: release_bundle.py minimum PLATFORM | name|identifier PLATFORM VERSION | bundle PLATFORM ARCHIVE VERSION")

#!/usr/bin/env python3
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
from android_publish import validate_notes
from build_number import build_number, parse as parse_version


ALL_PLATFORMS = ("android", "ipad", "mac", "linux", "windows")
METAINFO_PATH = Path("apps/layer-linux-gpu/art.capycanvas.CapyCanvas.metainfo.xml")


def read_cargo_version(root: Path = ROOT) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'^version = "([^"]+)"$', text, re.MULTILINE)
    if not match:
        raise ValueError("Cannot read workspace version from Cargo.toml")
    return match[1]


def parse_tag_message(message: str) -> tuple[str | None, bool, str]:
    lines = message.replace("\r\n", "\n").splitlines()
    platforms = None
    play_open_testing = False
    body_lines = []
    for index, line in enumerate(lines):
        if index == 0:
            continue
        stripped = line.strip()
        if stripped.lower().startswith("platforms:"):
            platforms = stripped.split(":", 1)[1].strip()
            continue
        if stripped.lower().startswith("play-open-testing:"):
            value = stripped.split(":", 1)[1].strip().lower()
            if value not in ("true", "false"):
                raise ValueError(f"Invalid Play-Open-Testing value: {value}")
            play_open_testing = value == "true"
            continue
        body_lines.append(line)
    notes = "\n".join(body_lines).strip()
    return platforms, play_open_testing, notes


def read_appstream_notes(version: str, root: Path = ROOT) -> str | None:
    tree = ET.parse(root / METAINFO_PATH)
    description = tree.find(f"releases/release[@version='{version}']/description")
    if description is None:
        return None
    collapse = lambda element: " ".join("".join(element.itertext()).split())
    return "\n\n".join(
        collapse(block) if block.tag == "p" else "\n".join(f"- {collapse(item)}" for item in block)
        for block in description
    )


def normalize_platforms(raw: str | None) -> list[str]:
    if raw is None or not raw.strip():
        return list(ALL_PLATFORMS)
    tokens = raw.replace(",", " ").split()
    unknown = [token for token in tokens if token not in ALL_PLATFORMS]
    if unknown:
        raise ValueError(f"Unknown platforms: {' '.join(unknown)}")
    selected = [name for name in ALL_PLATFORMS if name in tokens]
    if not selected:
        raise ValueError("Select at least one platform")
    return selected


def resolve(
    cargo_version: str,
    ref_type: str,
    ref_name: str,
    signed: bool,
    platforms_input: str = "",
    windows_packages_only: bool = False,
    tag_message: str = "",
    root: Path = ROOT,
) -> dict:
    beta = False
    label = cargo_version
    if ref_type == "tag":
        if ref_name == f"v{cargo_version}":
            beta = False
            label = cargo_version
        elif ref_name.startswith(f"v{cargo_version}-beta."):
            candidate = ref_name[1:]
            parsed = parse_version(candidate)
            if parsed.base != cargo_version or parsed.beta is None:
                raise ValueError(f"Tag {ref_name} does not match Cargo version {cargo_version}")
            beta = True
            label = candidate
        elif signed:
            raise ValueError(f"Tag {ref_name} must be v{cargo_version} or v{cargo_version}-beta.N")

    code = build_number(label)
    tag_platforms, play_open_testing, tag_notes = parse_tag_message(tag_message) if ref_type == "tag" else (None, False, "")

    explicit_platforms = bool(platforms_input.strip())
    if windows_packages_only:
        platforms = ["windows"]
    elif explicit_platforms:
        platforms = normalize_platforms(platforms_input)
    elif tag_platforms is not None:
        platforms = normalize_platforms(tag_platforms)
    else:
        platforms = list(ALL_PLATFORMS)

    if beta:
        appstream_notes = read_appstream_notes(cargo_version, root)
        notes = tag_notes or appstream_notes or f"Test build {label}."
        validate_notes(notes)
    else:
        appstream_notes = read_appstream_notes(cargo_version, root)
        if appstream_notes is None:
            if signed:
                raise ValueError(f"Describe the {cargo_version} release in the AppStream metainfo")
            notes = ""
        else:
            validate_notes(appstream_notes)
            notes = appstream_notes

    has_web = (not beta) and (not windows_packages_only) and (not explicit_platforms) and (tag_platforms is None)
    has_android = "android" in platforms
    has_linux = "linux" in platforms
    has_windows = "windows" in platforms
    apple_platforms = []
    apple_store_platforms = []
    if "ipad" in platforms:
        apple_platforms.append("ipad")
        apple_store_platforms.append("ipad")
    if "mac" in platforms:
        apple_platforms.append("mac")
        if not beta:
            apple_platforms.append("mac-store")
            apple_store_platforms.append("mac-store")

    return {
        "version": cargo_version,
        "label": label,
        "beta": "true" if beta else "false",
        "beta_version": label if beta else "",
        "build_number": str(code),
        "platforms": json.dumps(platforms, separators=(",", ":")),
        "has_web": "true" if has_web else "false",
        "has_android": "true" if has_android else "false",
        "has_linux": "true" if has_linux else "false",
        "has_windows": "true" if has_windows else "false",
        "has_mac": "true" if "mac" in apple_platforms else "false",
        "has_apple": "true" if apple_platforms else "false",
        "has_apple_store": "true" if apple_store_platforms else "false",
        "apple_platforms": json.dumps(apple_platforms or ["ipad"], separators=(",", ":")),
        "apple_store_platforms": json.dumps(apple_store_platforms or ["ipad"], separators=(",", ":")),
        "play_open_testing": "true" if (beta and play_open_testing) else "false",
        "notes": notes,
    }


def read_git_tag_message(ref_name: str, root: Path = ROOT) -> str:
    kind = subprocess.run(
        ["git", "-C", str(root), "cat-file", "-t", f"refs/tags/{ref_name}"],
        capture_output=True,
        text=True,
    )
    if kind.returncode != 0 or kind.stdout.strip() != "tag":
        return ""
    result = subprocess.run(
        ["git", "-C", str(root), "tag", "-l", "--format=%(contents)", ref_name],
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout


def write_github_output(outputs: dict, path: Path) -> None:
    with path.open("a", encoding="utf-8") as stream:
        for key, value in outputs.items():
            if "\n" in value:
                stream.write(f"{key}<<CAPY_EOF\n{value}\nCAPY_EOF\n")
            else:
                stream.write(f"{key}={value}\n")


def main() -> None:
    parser = argparse.ArgumentParser(description="Resolve release and beta workflow metadata.")
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    ref_type = os.environ.get("GITHUB_REF_TYPE", "branch")
    ref_name = os.environ.get("GITHUB_REF_NAME", "")
    signed = os.environ.get("SIGNED", "false") == "true"
    platforms_input = os.environ.get("PLATFORMS_INPUT", "")
    windows_packages_only = os.environ.get("WINDOWS_PACKAGES_ONLY", "false") == "true"
    tag_message = read_git_tag_message(ref_name, args.root) if ref_type == "tag" and ref_name else ""
    outputs = resolve(
        cargo_version=read_cargo_version(args.root),
        ref_type=ref_type,
        ref_name=ref_name,
        signed=signed,
        platforms_input=platforms_input,
        windows_packages_only=windows_packages_only,
        tag_message=tag_message,
        root=args.root,
    )
    if args.json:
        print(json.dumps(outputs, indent=2))
        return
    output_path = os.environ.get("GITHUB_OUTPUT")
    if output_path:
        write_github_output(outputs, Path(output_path))


if __name__ == "__main__":
    main()

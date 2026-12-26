#!/usr/bin/env python3
from pathlib import Path
import re
import sys
from typing import NamedTuple


MAX_MAJOR = 209
MAX_MINOR = 99
MAX_PATCH = 99
MAX_BETA = 989
RELEASE_SLOT = 990
LABEL_PATTERN = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-beta\.([1-9]\d*))?$")


class Version(NamedTuple):
    major: int
    minor: int
    patch: int
    beta: int | None

    @property
    def base(self) -> str:
        return f"{self.major}.{self.minor}.{self.patch}"


def parse(label: str) -> Version:
    match = LABEL_PATTERN.fullmatch(label)
    if not match:
        raise ValueError(f"Invalid version label: {label}")
    major, minor, patch = (int(match[i]) for i in (1, 2, 3))
    beta = int(match[4]) if match[4] is not None else None
    if not (1 <= major <= MAX_MAJOR):
        raise ValueError(f"Major version must be in 1..{MAX_MAJOR}: {label}")
    if not (0 <= minor <= MAX_MINOR):
        raise ValueError(f"Minor version must be in 0..{MAX_MINOR}: {label}")
    if not (0 <= patch <= MAX_PATCH):
        raise ValueError(f"Patch version must be in 0..{MAX_PATCH}: {label}")
    if beta is not None and not (1 <= beta <= MAX_BETA):
        raise ValueError(f"Beta number must be in 1..{MAX_BETA}: {label}")
    return Version(major, minor, patch, beta)


def build_number(label: str) -> int:
    version = parse(label)
    slot = version.beta if version.beta is not None else RELEASE_SLOT
    return version.major * 10_000_000 + version.minor * 100_000 + version.patch * 1_000 + slot


def next_beta(version: str, ls_remote_text: str) -> int:
    parsed = parse(version)
    if parsed.beta is not None:
        raise ValueError(f"Expected a base version without a beta suffix: {version}")
    pattern = re.compile(rf"refs/tags/v{re.escape(parsed.base)}-beta\.([1-9]\d*)$")
    highest = 0
    for line in ls_remote_text.splitlines():
        parts = line.strip().split()
        if len(parts) < 2 or parts[1].endswith("^{}"):
            continue
        match = pattern.fullmatch(parts[1])
        if match:
            highest = max(highest, int(match[1]))
    candidate = highest + 1
    if candidate > MAX_BETA:
        raise ValueError(f"No beta slots remain for {parsed.base} (next would be {candidate})")
    return candidate


def main() -> None:
    args = sys.argv[1:]
    try:
        if len(args) == 1:
            print(build_number(args[0]))
        elif len(args) == 2 and args[0] == "next-beta":
            print(next_beta(args[1], sys.stdin.read()))
        else:
            sys.exit(f"Usage: {Path(sys.argv[0]).name} VERSION_LABEL | next-beta VERSION")
    except ValueError as error:
        sys.exit(str(error))


if __name__ == "__main__":
    main()

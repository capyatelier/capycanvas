#!/usr/bin/env python3
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

APP = Path(__file__).resolve().parent
ROOT = APP.parents[1]
sys.path.insert(0, str(ROOT / "tools/build"))
from build_number import build_number, parse as parse_version


API_ORIGIN = "https://api.appstoreconnect.apple.com"
API_BASE = f"{API_ORIGIN}/v1"
BUNDLE_ID = "art.capycanvas.CapyCanvas"
ASC_PLATFORMS = {"ipad": "IOS", "mac-store": "MAC_OS"}
TOKEN_LIFETIME_SECONDS = 900
TOKEN_REFRESH_MARGIN_SECONDS = 120


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def read_der_length(data: bytes, offset: int) -> tuple[int, int]:
    first = data[offset]
    offset += 1
    if first < 0x80:
        return first, offset
    count = first & 0x7F
    if count == 0 or offset + count > len(data):
        raise ValueError("Invalid ASN.1 DER length")
    length = int.from_bytes(data[offset:offset + count], "big")
    return length, offset + count


def der_to_raw_p256(signature: bytes) -> bytes:
    if len(signature) < 8 or signature[0] != 0x30:
        raise ValueError("Expected ASN.1 DER sequence")
    seq_len, offset = read_der_length(signature, 1)
    if offset + seq_len != len(signature):
        raise ValueError("Truncated ASN.1 DER sequence")
    parts = []
    for _ in range(2):
        if offset >= len(signature) or signature[offset] != 0x02:
            raise ValueError("Expected ASN.1 DER integer")
        part_len, offset = read_der_length(signature, offset + 1)
        raw = signature[offset:offset + part_len]
        offset += part_len
        if len(raw) > 33 or (len(raw) == 33 and raw[0] != 0):
            raise ValueError("P-256 signature integer exceeds 32 bytes")
        raw = raw.lstrip(b"\x00")
        parts.append(raw.rjust(32, b"\x00"))
    if offset != len(signature):
        raise ValueError("Trailing bytes in ASN.1 DER signature")
    return parts[0] + parts[1]


def sign_es256(key_path: Path, message: bytes) -> bytes:
    result = subprocess.run(
        ["openssl", "dgst", "-sha256", "-sign", str(key_path)],
        input=message,
        capture_output=True,
        check=True,
    )
    return der_to_raw_p256(result.stdout)


def make_jwt(key_path: Path, key_id: str, issuer_id: str, now: int | None = None, signer=sign_es256) -> str:
    issued = int(time.time()) if now is None else now
    header = b64url(json.dumps({"alg": "ES256", "kid": key_id, "typ": "JWT"}, separators=(",", ":")).encode())
    payload = b64url(json.dumps({
        "iss": issuer_id,
        "iat": issued,
        "exp": issued + TOKEN_LIFETIME_SECONDS,
        "aud": "appstoreconnect-v1",
    }, separators=(",", ":")).encode())
    signing_input = f"{header}.{payload}".encode("ascii")
    signature = b64url(signer(key_path, signing_input))
    return f"{header}.{payload}.{signature}"


class AppStoreConnect:
    def __init__(self, key_path: Path, key_id: str, issuer_id: str,
                 clock=time.monotonic, now_fn=time.time, signer=sign_es256):
        self.key_path = key_path
        self.key_id = key_id
        self.issuer_id = issuer_id
        self.clock = clock
        self.now_fn = now_fn
        self.signer = signer
        self._token = None
        self._expires_at = 0.0

    def token(self) -> str:
        now = self.clock()
        if self._token is None or now >= self._expires_at - TOKEN_REFRESH_MARGIN_SECONDS:
            self._token = make_jwt(self.key_path, self.key_id, self.issuer_id, int(self.now_fn()), self.signer)
            self._expires_at = now + TOKEN_LIFETIME_SECONDS
        return self._token

    def request(self, method: str, path: str, body=None):
        url = path if path.startswith("https://") else f"{API_BASE}/{path.lstrip('/')}"
        headers = {"Authorization": f"Bearer {self.token()}"}
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body).encode()
        req = urllib.request.Request(url, method=method, data=data, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=60) as response:
                raw = response.read()
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as error:
            detail = error.read().decode("utf-8", errors="replace")
            raise ValueError(f"App Store Connect {error.code} on {method} {url}: {detail}") from error

    def get_all(self, path: str) -> list:
        items = []
        next_url = path
        while next_url:
            page = self.request("GET", next_url)
            items.extend(page.get("data", []))
            next_url = page.get("links", {}).get("next")
        return items


def find_app(client, bundle_id: str) -> str:
    query = urllib.parse.urlencode({"filter[bundleId]": bundle_id, "limit": "1"})
    apps = client.request("GET", f"apps?{query}").get("data", [])
    if not apps:
        raise ValueError(f"No App Store Connect app found for bundle ID {bundle_id}")
    return apps[0]["id"]


def wait_for_build(client, app_id: str, short_version: str, version_build: str, asc_platform: str,
                   timeout: float = 2700, poll_interval: float = 30,
                   clock=time.monotonic, sleep=time.sleep) -> dict:
    query = urllib.parse.urlencode({
        "filter[app]": app_id,
        "filter[version]": version_build,
        "filter[preReleaseVersion.version]": short_version,
        "filter[preReleaseVersion.platform]": asc_platform,
        "limit": "10",
    })
    deadline = clock() + timeout
    while True:
        builds = client.request("GET", f"builds?{query}").get("data", [])
        matching = [item for item in builds if item.get("attributes", {}).get("version") == version_build]
        if matching:
            build = matching[0]
            state = build.get("attributes", {}).get("processingState")
            if state == "VALID":
                return build
            if state in ("INVALID", "FAILED"):
                raise ValueError(f"TestFlight build {short_version} ({version_build}) failed processing: {state}")
        if clock() >= deadline:
            raise TimeoutError(f"Timed out waiting for TestFlight build {short_version} ({version_build}) on {asc_platform}")
        sleep(poll_interval)


def set_whats_new(client, build_id: str, notes: str) -> None:
    localizations = client.request("GET", f"builds/{build_id}/betaBuildLocalizations?limit=50").get("data", [])
    existing = [item for item in localizations if item.get("attributes", {}).get("locale") == "en-US"]
    if existing:
        loc_id = existing[0]["id"]
        client.request("PATCH", f"betaBuildLocalizations/{loc_id}", {
            "data": {"type": "betaBuildLocalizations", "id": loc_id, "attributes": {"whatsNew": notes}}
        })
    else:
        client.request("POST", "betaBuildLocalizations", {
            "data": {
                "type": "betaBuildLocalizations",
                "attributes": {"locale": "en-US", "whatsNew": notes},
                "relationships": {"build": {"data": {"type": "builds", "id": build_id}}},
            }
        })


def attach_beta_groups(client, app_id: str, build_id: str) -> dict:
    groups = client.get_all(f"apps/{app_id}/betaGroups?limit=200")
    auto_groups = []
    attached_internal = []
    attached_external = []
    for group in groups:
        attrs = group.get("attributes", {})
        name = attrs.get("name", group["id"])
        if attrs.get("hasAccessToAllBuilds"):
            auto_groups.append(name)
            continue
        client.request("POST", f"betaGroups/{group['id']}/relationships/builds", {
            "data": [{"type": "builds", "id": build_id}]
        })
        if attrs.get("isInternalGroup"):
            attached_internal.append(name)
        else:
            attached_external.append(name)
    return {
        "auto": auto_groups,
        "internal": attached_internal,
        "external": attached_external,
    }


def distribute(client, platform: str, label: str, notes: str, bundle_id: str = BUNDLE_ID,
               timeout: float = 2700, poll_interval: float = 30,
               clock=time.monotonic, sleep=time.sleep) -> dict:
    if platform not in ASC_PLATFORMS:
        raise ValueError(f"Unsupported TestFlight platform: {platform}")
    parsed = parse_version(label)
    short_version = parsed.base
    version_build = str(build_number(label))
    asc_platform = ASC_PLATFORMS[platform]

    app_id = find_app(client, bundle_id)
    build = wait_for_build(client, app_id, short_version, version_build, asc_platform,
                           timeout=timeout, poll_interval=poll_interval, clock=clock, sleep=sleep)
    build_id = build["id"]
    set_whats_new(client, build_id, notes)
    groups = attach_beta_groups(client, app_id, build_id)

    detail = client.request("GET", f"builds/{build_id}/buildBetaDetail")["data"]["attributes"]
    submitted_review = False
    if groups["external"] and detail.get("externalBuildState") == "READY_FOR_BETA_SUBMISSION":
        client.request("POST", "betaAppReviewSubmissions", {
            "data": {
                "type": "betaAppReviewSubmissions",
                "relationships": {"build": {"data": {"type": "builds", "id": build_id}}},
            }
        })
        submitted_review = True
        detail = client.request("GET", f"builds/{build_id}/buildBetaDetail")["data"]["attributes"]

    summary = {
        "build_id": build_id,
        "platform": asc_platform,
        "version": short_version,
        "build": version_build,
        "groups": groups,
        "submitted_review": submitted_review,
        "internal_state": detail.get("internalBuildState"),
        "external_state": detail.get("externalBuildState"),
    }
    print(json.dumps(summary, indent=2))
    return summary


def main() -> None:
    parser = argparse.ArgumentParser(description="Distribute an uploaded Apple build to TestFlight beta groups.")
    parser.add_argument("platform", choices=tuple(ASC_PLATFORMS))
    parser.add_argument("label")
    parser.add_argument("--bundle-id", default=BUNDLE_ID)
    parser.add_argument("--timeout", type=float, default=2700)
    parser.add_argument("--poll-interval", type=float, default=30)
    args = parser.parse_args()
    client = AppStoreConnect(
        Path(os.environ["CAPY_APPLE_KEY"]),
        os.environ["CAPY_APPLE_KEY_ID"],
        os.environ["CAPY_APPLE_ISSUER"],
    )
    distribute(client, args.platform, args.label, os.environ["NOTES"],
               bundle_id=args.bundle_id, timeout=args.timeout, poll_interval=args.poll_interval)


if __name__ == "__main__":
    main()

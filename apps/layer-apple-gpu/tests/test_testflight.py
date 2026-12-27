import base64
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import testflight


class FakeASC:
    def __init__(self, responses):
        self.responses = list(responses)
        self.calls = []

    def request(self, method, path, body=None):
        self.calls.append((method, path, body))
        resource = path.removeprefix(testflight.API_BASE + "/")
        if resource.count("/") >= 2 and "?" in resource and "filter" in resource.split("?", 1)[1]:
            raise AssertionError(f"App Store Connect refuses filters on related resources: {method} {path}")
        if not self.responses:
            raise AssertionError(f"Unexpected ASC call: {method} {path}")
        expected_method, prefix, reply = self.responses.pop(0)
        if method != expected_method or not path.startswith(prefix):
            raise AssertionError(f"Expected {expected_method} {prefix}*, got {method} {path}")
        return reply

    def get_all(self, path):
        items = []
        next_url = path
        while next_url:
            page = self.request("GET", next_url)
            items.extend(page.get("data", []))
            next_url = page.get("links", {}).get("next")
        return items


class TestFlightJwtTests(unittest.TestCase):
    def test_es256_jwt_signs_and_verifies_with_real_p256_key(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            ec_key = root / "ec.pem"
            p8_key = root / "key.p8"
            pub_key = root / "pub.pem"
            subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(ec_key)], check=True)
            subprocess.run(["openssl", "pkcs8", "-topk8", "-nocrypt", "-in", str(ec_key), "-out", str(p8_key)], check=True)
            subprocess.run(["openssl", "pkey", "-in", str(p8_key), "-pubout", "-out", str(pub_key)], check=True)

            token = testflight.make_jwt(p8_key, "KEY123", "ISS456", now=1_700_000_000)
            parts = token.split(".")
            self.assertEqual(len(parts), 3)
            pad = lambda s: s + "=" * (-len(s) % 4)
            header = json.loads(base64.urlsafe_b64decode(pad(parts[0])))
            payload = json.loads(base64.urlsafe_b64decode(pad(parts[1])))
            raw_sig = base64.urlsafe_b64decode(pad(parts[2]))
            self.assertEqual(header, {"alg": "ES256", "kid": "KEY123", "typ": "JWT"})
            self.assertEqual(payload, {"iss": "ISS456", "iat": 1_700_000_000, "exp": 1_700_000_900, "aud": "appstoreconnect-v1"})
            self.assertEqual(len(raw_sig), 64)

            r = raw_sig[:32].lstrip(b"\x00")
            if r[0] & 0x80:
                r = b"\x00" + r
            s = raw_sig[32:].lstrip(b"\x00")
            if s[0] & 0x80:
                s = b"\x00" + s
            der = bytes([0x30, 4 + len(r) + len(s), 0x02, len(r)]) + r + bytes([0x02, len(s)]) + s
            sig_path = root / "sig.der"
            sig_path.write_bytes(der)
            verify = subprocess.run(
                ["openssl", "dgst", "-sha256", "-verify", str(pub_key), "-signature", str(sig_path)],
                input=f"{parts[0]}.{parts[1]}".encode("ascii"),
                capture_output=True,
            )
            self.assertEqual(verify.returncode, 0, verify.stderr)

    def test_token_refreshes_before_twenty_minute_expiry(self):
        now = [1000.0]
        signed = []

        def fake_signer(key_path, msg):
            signed.append(now[0])
            return b"\x01" * 64

        client = testflight.AppStoreConnect(
            Path("key.p8"), "KID", "ISS",
            clock=lambda: now[0], now_fn=lambda: now[0], signer=fake_signer,
        )
        first = client.token()
        now[0] += 700
        self.assertEqual(client.token(), first)
        self.assertEqual(len(signed), 1)
        now[0] += 200
        second = client.token()
        self.assertNotEqual(second, first)
        self.assertEqual(len(signed), 2)


class TestFlightDistributeTests(unittest.TestCase):
    def test_polls_patches_existing_notes_skips_auto_groups_and_submits_review(self):
        now = [0.0]
        slept = []

        def sleep(seconds):
            slept.append(seconds)
            now[0] += seconds

        client = FakeASC([
            ("GET", "apps?", {"data": [{"id": "app-1"}]}),
            ("GET", "builds?", {"data": [{"id": "b-1", "attributes": {"version": "10200001", "processingState": "PROCESSING"}}]}),
            ("GET", "builds?", {"data": [{"id": "b-1", "attributes": {"version": "10200001", "processingState": "VALID"}}]}),
            ("GET", "builds/b-1/betaBuildLocalizations?", {"data": [{"id": "loc-de", "attributes": {"locale": "de-DE"}}, {"id": "loc-1", "attributes": {"locale": "en-US"}}]}),
            ("PATCH", "betaBuildLocalizations/loc-1", {}),
            ("GET", "apps/app-1/betaGroups?", {
                "data": [
                    {"id": "g-auto", "attributes": {"name": "All Staff", "isInternalGroup": True, "hasAccessToAllBuilds": True}},
                    {"id": "g-int", "attributes": {"name": "Targeted Internal", "isInternalGroup": True, "hasAccessToAllBuilds": False}},
                ],
                "links": {"next": "https://api.appstoreconnect.apple.com/v1/apps/app-1/betaGroups?cursor=2"},
            }),
            ("GET", "https://api.appstoreconnect.apple.com/v1/apps/app-1/betaGroups?cursor=2", {
                "data": [
                    {"id": "g-ext", "attributes": {"name": "Public Beta", "isInternalGroup": False, "hasAccessToAllBuilds": False}},
                ],
                "links": {},
            }),
            ("POST", "betaGroups/g-int/relationships/builds", {}),
            ("POST", "betaGroups/g-ext/relationships/builds", {}),
            ("GET", "builds/b-1/buildBetaDetail", {"data": {"attributes": {"internalBuildState": "IN_BETA_TESTING", "externalBuildState": "READY_FOR_BETA_SUBMISSION"}}}),
            ("POST", "betaAppReviewSubmissions", {}),
            ("GET", "builds/b-1/buildBetaDetail", {"data": {"attributes": {"internalBuildState": "IN_BETA_TESTING", "externalBuildState": "WAITING_FOR_BETA_REVIEW"}}}),
        ])
        summary = testflight.distribute(client, "ipad", "1.2.0-beta.1", "Fix UT3 crash",
                                        timeout=120, poll_interval=10, clock=lambda: now[0], sleep=sleep)
        self.assertEqual(slept, [10])
        self.assertEqual(summary["groups"], {"auto": ["All Staff"], "internal": ["Targeted Internal"], "external": ["Public Beta"]})
        self.assertTrue(summary["submitted_review"])
        self.assertEqual(summary["external_state"], "WAITING_FOR_BETA_REVIEW")
        self.assertFalse(any("g-auto" in path for _, path, _ in client.calls))
        self.assertIn("filter%5BpreReleaseVersion.version%5D=1.2.0", client.calls[1][1])
        self.assertIn("filter%5BpreReleaseVersion.platform%5D=IOS", client.calls[1][1])

    def test_creates_notes_and_skips_review_when_no_external_group_or_already_approved(self):
        client = FakeASC([
            ("GET", "apps?", {"data": [{"id": "app-1"}]}),
            ("GET", "builds?", {"data": [{"id": "b-2", "attributes": {"version": "10200002", "processingState": "VALID"}}]}),
            ("GET", "builds/b-2/betaBuildLocalizations?", {"data": [{"id": "loc-de", "attributes": {"locale": "de-DE"}}]}),
            ("POST", "betaBuildLocalizations", {}),
            ("GET", "apps/app-1/betaGroups?", {
                "data": [{"id": "g-auto", "attributes": {"name": "Internal", "isInternalGroup": True, "hasAccessToAllBuilds": True}}],
                "links": {},
            }),
            ("GET", "builds/b-2/buildBetaDetail", {"data": {"attributes": {"internalBuildState": "IN_BETA_TESTING", "externalBuildState": "READY_FOR_BETA_TESTING"}}}),
        ])
        summary = testflight.distribute(client, "ipad", "1.2.0-beta.2", "iPad beta", timeout=60, poll_interval=1)
        self.assertFalse(summary["submitted_review"])
        self.assertEqual(summary["platform"], "IOS")
        with self.assertRaisesRegex(ValueError, "Unsupported TestFlight platform: mac-store"):
            testflight.distribute(client, "mac-store", "1.2.0-beta.2", "Mac beta")
        self.assertEqual(client.calls[3][0], "POST")

    def test_fails_fast_on_invalid_or_failed_processing_state(self):
        for state in ("INVALID", "FAILED"):
            with self.subTest(state=state):
                client = FakeASC([
                    ("GET", "apps?", {"data": [{"id": "app-1"}]}),
                    ("GET", "builds?", {"data": [{"id": "b-3", "attributes": {"version": "10200003", "processingState": state}}]}),
                ])
                with self.assertRaisesRegex(ValueError, f"failed processing: {state}"):
                    testflight.distribute(client, "ipad", "1.2.0-beta.3", "Notes", timeout=600, poll_interval=30)


if __name__ == "__main__":
    unittest.main()

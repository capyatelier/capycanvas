import json
from pathlib import Path
import tempfile
import unittest

import bench_analyze
import bench_android

APP = "art.capycanvas.cc9_benchtools_main"
OTHER = "art.capycanvas.cc9_benchtools_base"
UID = 11605
PNG = b"\x89PNG\r\n\x1a\n" + (13).to_bytes(4, "big") + b"IHDR" + (2880).to_bytes(4, "big") + (1800).to_bytes(4, "big")


def histogram(name, buckets):
    return f"{name} histogram is as below:\n" + " ".join(f"{ms}ms={count}" for ms, count in sorted(buckets.items()))


def layer(name, uid, frames, p2p=None, post=None):
    return "\n".join(["displayRefreshRate = 120 fps", "renderRate = 120 fps", f"uid = {uid}", f"layerName = {name}", "packageName = ",
                      f"totalFrames = {frames}", "totalTimelineFrames = 7", "Jank payload for this layer:",
                      histogram("present2present", p2p or {}), histogram("latch2present", {11: frames}),
                      histogram("post2present", post or {})]) + "\n"


def dump(layers, client=0):
    head = "\n".join(["SurfaceFlinger TimeStats:", "totalFrames = 999", "missedFrames = 0", f"clientCompositionFrames = {client}",
                      histogram("presentToPresent", {8: 4}), histogram("frameDuration", {1: 4})]) + "\n\n"
    return head + "\n".join(layers)


class ParseTimestatsTest(unittest.TestCase):
    def test_layers_carry_their_uid_frames_and_histograms(self):
        text = dump([layer("bbq-wrapper#1", UID, 586, {8: 564, 16: 20, 1000: 1}, {12: 6, 13: 16}), layer("StatusBar#87", 10147, 1)], client=3)
        stats = bench_android.parse_timestats(text)
        self.assertEqual(stats["client_composition_frames"], 3)
        self.assertEqual(sorted(stats["layers"]), ["StatusBar#87", "bbq-wrapper#1"])
        wrapper = stats["layers"]["bbq-wrapper#1"]
        self.assertEqual((wrapper["uid"], wrapper["frames"]), (UID, 586))
        self.assertEqual(dict(wrapper["histograms"]["present2present"]), {8: 564, 16: 20, 1000: 1})
        self.assertEqual(dict(wrapper["histograms"]["post2present"]), {12: 6, 13: 16})

    def test_global_totals_and_histograms_are_not_a_layer(self):
        stats = bench_android.parse_timestats(dump([layer("bbq-wrapper#1", UID, 5)], client=2))
        self.assertEqual(list(stats["layers"]), ["bbq-wrapper#1"])
        self.assertEqual(stats["layers"]["bbq-wrapper#1"]["frames"], 5)

    def test_a_layer_listed_twice_adds_up(self):
        stats = bench_android.parse_timestats(dump([layer("bbq-wrapper#1", UID, 5, {8: 5}), layer("bbq-wrapper#1", UID, 7, {8: 3, 16: 4})]))
        self.assertEqual(stats["layers"]["bbq-wrapper#1"]["frames"], 12)
        self.assertEqual(dict(stats["layers"]["bbq-wrapper#1"]["histograms"]["present2present"]), {8: 8, 16: 4})

    def test_app_frames_count_only_the_apps_uid(self):
        stats = bench_android.parse_timestats(dump([layer("a", UID, 5), layer("b", UID, 7), layer("c", 10147, 100)]))
        self.assertEqual(bench_android.app_frames(stats, UID), 12)
        self.assertEqual(bench_android.busiest_layer(stats, UID)["frames"], 7)
        self.assertIsNone(bench_android.busiest_layer(stats, 1))


class ReportedMetricsTest(unittest.TestCase):
    stats = bench_android.parse_timestats(dump([layer("bbq-wrapper#1", UID, 600, {8: 560, 16: 38, 40: 1, 1000: 1}, {12: 300, 13: 295, 30: 5}),
                                                layer("popup#2", UID, 10, {16: 9}, {40: 10})], client=4))

    def test_a_moving_step_reports_rate_gaps_latency_and_client_composition(self):
        reported = bench_android.reported(self.stats, UID, 5000)
        self.assertEqual(reported["fps"], {"kind": "ratio", "samples": [[600, 5000]], "evidence": "timestats"})
        gaps = reported["gap_p99_ms"]["samples"]
        self.assertEqual((len(gaps), max(gaps), reported["gap_p99_ms"]["kind"]), (599, 40, "p99"))
        self.assertEqual(reported["post_to_present_p50_ms"]["samples"], [12] * 300 + [13] * 295 + [30] * 5)
        self.assertEqual(reported["post_to_present_p99_ms"]["kind"], "p99")
        self.assertEqual(reported["client_composition_frames"]["samples"], [4])

    def test_a_tap_step_reports_frames_without_a_rate(self):
        reported = bench_android.reported(self.stats, UID)
        self.assertNotIn("fps", reported)
        self.assertNotIn("gap_p99_ms", reported)
        self.assertEqual(reported["presented_frames"]["samples"], [600])

    def test_no_app_frames_report_nothing(self):
        self.assertEqual(bench_android.reported(self.stats, 7, 5000), {})

    def test_the_analyzer_rates_reported_frames_against_the_tier(self):
        reported = bench_android.reported(self.stats, UID, 5000)
        step = {"begin_ns": 0, "end_ns": 5_000_000_000, "reported": reported}
        metrics = bench_analyze.step_metrics(step, {}, [], False)
        self.assertAlmostEqual(bench_analyze.statistic(metrics["fps"]["kind"], metrics["fps"]["samples"]), 120.0)
        self.assertEqual(metrics["gap_p99_ms"]["evidence"], "timestats")


class ParsingTest(unittest.TestCase):
    def test_marks_are_name_and_boottime(self):
        self.assertEqual(bench_android.parse_marks("stroke_start 1500\nnoise\nstroke_end 9000\n"), {"stroke_start": 1500, "stroke_end": 9000})

    def test_focus_names_the_package_not_the_activity(self):
        self.assertEqual(bench_android.focused_package(f"  mCurrentFocus=Window{{4fe2 u0 {APP}/art.capycanvas.gpu.GpuActivity}}"), APP)
        self.assertEqual(bench_android.focused_package("mCurrentFocus=Window{1a2 u0 com.android.chrome/org.chromium.Main}"), "com.android.chrome")
        self.assertIsNone(bench_android.focused_package("mCurrentFocus=Window{1a2 u0 NotificationShade}"))
        self.assertIsNone(bench_android.focused_package("mCurrentFocus=null"))

    def test_package_uid_needs_the_exact_package(self):
        text = f"package:{OTHER}_2 uid:11000\npackage:{OTHER} uid:11606\n"
        self.assertEqual(bench_android.package_uid(text, OTHER), 11606)
        self.assertIsNone(bench_android.package_uid(text, APP))

    def test_png_size_reads_the_header(self):
        self.assertEqual(bench_android.png_size(PNG), (2880, 1800))
        with self.assertRaises(ValueError):
            bench_android.png_size(b"not a png at all, long enough to slice")

    def test_density_prefers_the_override(self):
        self.assertEqual(bench_android.density_of("Physical density: 280"), 280)
        self.assertEqual(bench_android.density_of("Physical density: 280\nOverride density: 320"), 320)

    def test_application_ids_stay_under_the_sessions_id(self):
        ids = bench_android.application_ids("art.capycanvas.cc9_benchtools", ["v1.0.15", "g8b0fad1e9"])
        self.assertEqual(ids, {"v1.0.15": "art.capycanvas.cc9_benchtools_v1_0_15", "g8b0fad1e9": "art.capycanvas.cc9_benchtools_g8b0fad1e9"})

    def test_geometry_scales_the_toolbar_with_density(self):
        shape = bench_android.geometry(2880, 1800, 320)
        self.assertEqual(shape["menu"], (174, 64))
        self.assertEqual([round(value) for value in shape["stroke"][:2]], [1440, 990])


class FakeAdb:
    def __init__(self, focus, stats=None):
        self.focus, self.moving_stats, self.calls = list(focus), stats or dump([layer("bbq-wrapper#1", UID, 40, {8: 39}, {12: 40})]), []
        self.dumps_since_launch = self.injected = 0
        self.foreground = APP

    def __call__(self, *args, binary=False, check=True):
        self.calls.append(args)
        command = args[1] if args[0] == "shell" else ""
        if args[0] == "exec-out":
            return PNG
        if "mCurrentFocus" in command:
            return f"mCurrentFocus=Window{{1 u0 {self.focus.pop(0) if self.focus else self.foreground}/x}}"
        if "--timestats -dump" in command:
            self.dumps_since_launch += 1
            return self.moving_stats if self.injected else dump([layer("bbq-wrapper#1", UID, 40 if self.dumps_since_launch == 1 else 0)])
        if "app_process" in command:
            self.injected += 1
            words = command.split()[4:]
            kind = next(word for word in ("stroke", "hover", "pan", "tap", "undo") if word in words)
            return f"{kind}_start 1000000000\n{kind}_end 6000000000\n"
        if "am start" in command:
            self.dumps_since_launch = self.injected = 0
            self.foreground = command.split("-n ")[1].split("/")[0]
            return "Status: ok\n"
        return ""

    def commands(self, needle):
        return [index for index, call in enumerate(self.calls) if needle in " ".join(call)]


class NoSleep:
    def __init__(self):
        self.now = 0.0

    def sleep(self, seconds):
        self.now += seconds

    def clock(self):
        return self.now


def tablet(adb):
    timer = NoSleep()
    return bench_android.Tablet(adb, timer.sleep, timer.clock)


class ForegroundGuardTest(unittest.TestCase):
    def test_input_goes_out_when_the_app_holds_focus(self):
        adb = FakeAdb([APP, APP])
        marks = tablet(adb).inject(APP, "pen", "1 2 3 4 stroke 1 6", "stroke")
        self.assertEqual(marks["stroke_end"], 6_000_000_000)
        self.assertEqual(len(adb.commands("app_process")), 1)

    def test_another_foreground_app_stops_the_run_before_any_input(self):
        adb = FakeAdb(["com.android.chrome"])
        with self.assertRaisesRegex(bench_android.Stray, "before stroke: com.android.chrome has focus"):
            tablet(adb).inject(APP, "pen", "1 2 3 4 stroke 1 6", "stroke")
        self.assertEqual(adb.commands("app_process"), [])

    def test_focus_lost_during_a_gesture_is_reported_after_it(self):
        adb = FakeAdb([APP, "com.android.systemui"])
        with self.assertRaisesRegex(bench_android.Stray, "after stroke: com.android.systemui"):
            tablet(adb).inject(APP, "pen", "1 2 3 4 stroke 1 6", "stroke")

    def test_a_missing_focus_is_retried_then_refused(self):
        replies = ["mCurrentFocus=null"] * bench_android.FOCUS_TRIES
        quiet = tablet(FakeAdb([]))
        quiet.adb = lambda *args, **options: replies.pop(0)
        with self.assertRaisesRegex(bench_android.Stray, "before stroke: no window has focus"):
            quiet.require_focus(APP, "before stroke")
        self.assertEqual(replies, [])


class MeasureTest(unittest.TestCase):
    entry = {"app_id": APP, "uid": UID, "label": "main"}

    def test_the_launch_screenshot_comes_before_the_first_input_and_every_input_is_guarded(self):
        adb = FakeAdb([])
        with tempfile.TemporaryDirectory() as directory:
            steps, size = bench_android.measure(tablet(adb), self.entry, directory, 280)
            self.assertTrue((Path(directory) / "launch.png").is_file())
            self.assertTrue((Path(directory) / "menu.png").is_file())
        self.assertEqual(size, (2880, 1800))
        self.assertEqual([step["id"] for step in steps], ["draw.pen", "ui.hover", "nav.pan", "ui.menu"])
        injections = adb.commands("app_process")
        self.assertLess(adb.commands("screencap")[0], injections[0])
        for index in injections:
            self.assertIn("mCurrentFocus", " ".join(adb.calls[index - 1]))
            self.assertIn("mCurrentFocus", " ".join(adb.calls[index + 1]))
        self.assertEqual(adb.commands("--timestats -enable")[0], adb.commands("--timestats -clear")[0] - 1)

    def test_steps_carry_the_marks_window_and_reported_metrics(self):
        with tempfile.TemporaryDirectory() as directory:
            steps, _ = bench_android.measure(tablet(FakeAdb([])), self.entry, directory, 280)
        pen, menu = steps[0], steps[3]
        self.assertEqual((pen["begin_ns"], pen["end_ns"], pen["status"]), (1_000_000_000, 6_000_000_000, "ok"))
        self.assertEqual(pen["reported"]["fps"]["samples"], [[40, 5000.0]])
        self.assertNotIn("fps", menu["reported"])


class SessionTest(unittest.TestCase):
    def record(self, directory, keep=False):
        entries = {label: {"label": label, "app_id": f"{OTHER}_{label}", "apk": f"/x/{label}.apk", "apk_sha256": "ab" * 32, "commit": "c" * 40}
                   for label in ("a", "b")}
        return {"device": "huion", "entries": entries, "dex": "/x/classes.dex", "keep_installed": keep,
                "order": [{"version": "a", "pass": 1, "cold": False}, {"version": "b", "pass": 1, "cold": False}]}

    def run_session(self, adb, record, directory):
        timer = NoSleep()
        bench_android.session(adb, record, directory, OTHER, timer.sleep, timer.clock)

    def adb_for(self, focus=None):
        class Uids(FakeAdb):
            def __call__(inner, *args, **options):
                if args[0] == "shell" and "pm list packages" in args[1]:
                    inner.calls.append(args)
                    app = args[1].split()[-1]
                    return f"package:{app} uid:{UID}"
                if args[0] == "shell" and "wm size" in args[1]:
                    return "Physical size: 2880x1800"
                if args[0] == "shell" and "wm density" in args[1]:
                    return "Physical density: 280"
                if args[0] == "shell" and "font_scale" in args[1]:
                    return "null"
                return super().__call__(*args, **options)
        return Uids(focus or [])

    def test_passes_land_where_the_analyzer_reads_them(self):
        adb = self.adb_for()
        with tempfile.TemporaryDirectory() as directory:
            self.run_session(adb, self.record(directory), Path(directory) / "huion")
            info = json.loads((Path(directory) / "huion/a/pass-1/pass.json").read_text())
            self.assertEqual((info["tier"], info["refresh_hz"], info["pass"], info["frames_evidence"]), ("low", 60.0, 1, "timestats"))
            self.assertEqual(info["app_id"], f"{OTHER}_a")
            run = Path(directory) / "run.json"
            run.write_text(json.dumps({"versions": ["a", "b"], "devices": {"huion": {}}, "date": "2026-12-07"}))
            summary = bench_analyze.analyze_run(Path(directory))
            self.assertIn("fps", summary["devices"]["huion"]["steps"]["draw.pen"]["metrics"])
            self.assertIn("draw.pen", bench_analyze.format_table(summary))

    def test_timestats_are_enabled_and_own_apps_removed_when_a_run_stops(self):
        adb = self.adb_for(["com.android.chrome"] * 10)
        with tempfile.TemporaryDirectory() as directory, self.assertRaises(bench_android.Stray):
            self.run_session(adb, self.record(directory), Path(directory) / "huion")
        self.assertEqual(adb.commands("app_process"), [])
        self.assertIn("--timestats -enable", " ".join(adb.calls[adb.commands("--timestats -enable")[-1]]))
        self.assertGreater(adb.commands("--timestats -enable")[-1], adb.commands("screencap")[0])
        self.assertEqual(len(adb.commands("uninstall")), 2)
        self.assertEqual(len(adb.commands("rm -f")), 1)

    def test_keep_installed_leaves_the_apps(self):
        adb = self.adb_for()
        with tempfile.TemporaryDirectory() as directory:
            self.run_session(adb, self.record(directory, keep=True), Path(directory) / "huion")
        self.assertEqual(adb.commands("uninstall"), [])

    def test_an_id_outside_the_sessions_is_refused_before_anything_installs(self):
        adb = self.adb_for()
        record = self.record("x")
        record["entries"]["a"]["app_id"] = "art.capycanvas.editor"
        with tempfile.TemporaryDirectory() as directory, self.assertRaises(SystemExit):
            self.run_session(adb, record, Path(directory) / "huion")
        self.assertEqual(adb.calls, [])


if __name__ == "__main__":
    unittest.main()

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
PAPER, GREY, INK = (244, 241, 234), (233, 233, 233), (30, 30, 30)


def raw(width, height, fill=PAPER, boxes=(), header=16):
    rgba = bytearray(bytes([*fill, 255]) * (width * height))
    for color, x0, y0, x1, y1 in boxes:
        for y in range(y0, y1):
            rgba[(y * width + x0) * 4:(y * width + x1) * 4] = bytes([*color, 255]) * (x1 - x0)
    return width.to_bytes(4, "little") + height.to_bytes(4, "little") + (1).to_bytes(4, "little") + bytes(header - 12) + bytes(rgba)


TOOLBAR = (INK, 100, 20, 400, 60)
COVER, DISSOLVE = raw(1280, 800, GREY), raw(1280, 800, (200, 200, 200), [TOOLBAR])
TABLET = raw(1280, 800, boxes=[TOOLBAR])
SLID = raw(1280, 800, boxes=[TOOLBAR, (INK, 20, 150, 50, 170), (INK, 1000, 100, 1100, 120), (INK, 500, 400, 560, 460)])
CONTROLS = {"ui.size_slider": (20, 100, 50, 300), "Layers panel": (1140, 10, 1180, 50), "layers.opacity": (960, 100, 1240, 120)}
TREE = '<hierarchy><node content-desc="Brush size" text="" bounds="[20,100][50,300]" /><node content-desc="" text="Layers panel" bounds="[1140,10][1180,50]" />' \
    '<node content-desc="Brush opacity" text="" bounds="[20,320][50,520]" /><node content-desc="Opacity" text="" bounds="[960,100][1240,120]" />' \
    '<node content-desc="Create" text="" bounds="[940,620][1020,660]" /></hierarchy>'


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
        self.assertEqual((reported["gap_longest_ms"]["samples"], reported["gap_overflow_frames"]["samples"]), ([1000], [1]))
        self.assertEqual(reported["post_to_present_p50_ms"]["samples"], [12] * 300 + [13] * 295 + [30] * 5)
        self.assertEqual(reported["post_to_present_p99_ms"]["kind"], "p99")
        self.assertEqual(reported["client_composition_frames"]["samples"], [4])

    def test_the_longest_gap_is_the_largest_bucket_that_holds_frames(self):
        stats = bench_android.parse_timestats(dump([layer("bbq-wrapper#1", UID, 90, {16: 80, 33: 9, 50: 0, 1000: 0})]))
        reported = bench_android.reported(stats, UID, 1500)
        self.assertEqual((reported["gap_longest_ms"]["samples"], reported["gap_overflow_frames"]["samples"]), ([33], [0]))

    def test_a_tap_step_reports_frames_without_a_rate(self):
        reported = bench_android.reported(self.stats, UID)
        self.assertNotIn("fps", reported)
        self.assertNotIn("gap_p99_ms", reported)
        self.assertNotIn("gap_longest_ms", reported)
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
        self.assertEqual(shape["menu"], (276, 64))
        self.assertEqual([round(value) for value in shape["stroke"][:2]], [1440, 990])

    def test_a_phone_targets_its_rail_in_landscape_and_refuses_portrait(self):
        shape = bench_android.geometry(2280, 1080, 420)
        self.assertEqual([round(value) for value in shape["menu"]], [189, 388])
        cx, cy, rx, ry = shape["hover"]
        self.assertLess(rx, ry)
        self.assertLess(cy - ry, shape["menu"][1])
        with self.assertRaisesRegex(SystemExit, "landscape"):
            bench_android.geometry(1080, 2280, 420)

    def test_a_control_is_found_by_its_exact_name(self):
        named = [*bench_android.SLIDERS.items(), (bench_android.LAYERS_BUTTON, bench_android.LAYERS_BUTTON)]
        self.assertEqual({step: bench_android.control_box(TREE, label) for step, label in named}, CONTROLS)
        self.assertIsNone(bench_android.control_box(TREE, "Brush"))

    def test_a_slider_sweeps_the_middle_of_its_longer_side(self):
        self.assertEqual(bench_android.slider_ends((20, 100, 50, 300)), ((35, 260), (35, 140)))
        self.assertEqual(bench_android.slider_ends((960, 100, 1240, 120)), ((1016, 110), (1184, 110)))

    def test_raw_captures_with_either_header_give_their_pixels(self):
        for header in (12, 16):
            image = bench_android.raw_image(raw(4, 2, boxes=[(INK, 1, 1, 2, 2)], header=header))
            self.assertEqual(image[:2], (4, 2))
            self.assertEqual((bench_android.pixel(image, 0, 0), bench_android.pixel(image, 1, 1)), (PAPER, INK))
        with self.assertRaises(ValueError):
            bench_android.raw_image(raw(4, 2)[:20])

    def test_blank_paper_needs_paper_under_the_whole_stroke(self):
        shape = bench_android.geometry(1280, 800, 180)
        cx, cy, rx, _ = shape["stroke"]
        self.assertTrue(bench_android.on_paper(bench_android.raw_image(TABLET), shape))
        self.assertTrue(bench_android.on_paper(bench_android.raw_image(raw(1280, 800, (237, 237, 237))), shape))
        retained = raw(1280, 800, boxes=[(INK, round(cx + rx) - 3, round(cy) - 3, round(cx + rx) + 3, round(cy) + 3)])
        self.assertFalse(bench_android.on_paper(bench_android.raw_image(retained), shape))
        self.assertFalse(bench_android.on_paper(bench_android.raw_image(raw(1280, 800, GREY)), shape))


class JourneysTest(unittest.TestCase):
    shape = bench_android.geometry(2880, 1800, 320)

    def summary(self, flags, step="draw.pen"):
        versions = {"a": {"flag": None}, **{f"b{index}": {"flag": flag} for index, flag in enumerate(flags)}}
        return {"devices": {"huion": {"steps": {step: {"metrics": {"gap_longest_ms": {"versions": versions}}}}}}}

    def test_a_subset_keeps_the_journey_order(self):
        ids = [gesture["id"] for gesture in bench_android.gestures(self.shape, [bench_android.JOURNEYS[name] for name in ("menu", "pen")])]
        self.assertEqual(ids, ["draw.pen", "ui.menu"])

    def test_a_slider_drag_starts_where_its_priming_sweep_ended(self):
        size, = bench_android.gestures(self.shape, ["ui.size_slider"], CONTROLS)
        self.assertEqual((size["arguments"], size["mark"]), ("drag 35 140 35 260 6", "drag"))

    def test_journeys_must_be_known(self):
        args = bench_android.parse(["run", "--device", "huion", "--versions", "a,b", "--journeys", "pen,menu"])
        self.assertEqual(args.journeys, ["pen", "menu"])
        with self.assertRaises(SystemExit):
            bench_android.parse(["run", "--device", "huion", "--versions", "a,b", "--journeys", "pen,zoom"])

    def test_regressed_or_ambiguous_journeys_run_again(self):
        self.assertEqual(bench_android.rerun_journeys(self.summary(["ambiguous"]), "huion", 3), ["pen"])
        self.assertEqual(bench_android.rerun_journeys(self.summary([None, "regressed"], "nav.pan"), "huion", 3), ["pan"])

    def test_settled_flags_and_long_runs_do_not_run_again(self):
        self.assertEqual(bench_android.rerun_journeys(self.summary(["improved", None]), "huion", 3), [])
        self.assertEqual(bench_android.rerun_journeys(self.summary(["ambiguous"]), "huion", bench_android.RERUN_PASSES), [])
        self.assertEqual(bench_android.rerun_journeys({"devices": {}}, "huion", 3), [])


class FakeAdb:
    slides = True

    def __init__(self, focus, stats=None, screens=()):
        self.focus, self.moving_stats, self.calls = list(focus), stats or dump([layer("bbq-wrapper#1", UID, 40, {8: 39}, {12: 40})]), []
        self.screens = list(screens)
        self.moved = self.slid = False
        self.foreground = APP

    def __call__(self, *args, binary=False, check=True):
        self.calls.append(args)
        command = args[1] if args[0] == "shell" else ""
        if args[0] == "exec-out":
            if "-p" in args:
                return PNG
            screen = self.screens.pop(0) if self.screens else SLID if self.slid else TABLET
            self.moved = screen in (COVER, DISSOLVE)
            return screen
        if command.startswith("cat "):
            return TREE
        if "mCurrentFocus" in command:
            return f"mCurrentFocus=Window{{1 u0 {self.focus.pop(0) if self.focus else self.foreground}/x}}"
        if "--timestats -clear" in command:
            self.moved = False
        if "--timestats -dump" in command:
            return self.moving_stats if self.moved else dump([layer("bbq-wrapper#1", UID, 0)])
        if "app_process" in command:
            self.moved = True
            words = command.split()[4:]
            kind = next(word for word in ("stroke", "hover", "pan", "tap", "undo", "new", "layer", "swipe", "drag") if word in words)
            self.slid = kind == "swipe" and self.slides
            return f"{kind}_start 1000000000\n{kind}_end 6000000000\n"
        if "am start" in command:
            self.moved = True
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

    def test_a_control_the_app_never_shows_stops_the_run(self):
        adb = FakeAdb([])
        self.assertEqual(tablet(adb).control(APP, "Opacity"), CONTROLS["layers.opacity"])
        with self.assertRaisesRegex(RuntimeError, "shows no Flow control"):
            tablet(adb).control(APP, "Flow")
        self.assertEqual(adb.commands("app_process"), [])

    def test_a_missing_focus_is_retried_then_refused(self):
        replies = ["mCurrentFocus=null"] * bench_android.FOCUS_TRIES
        quiet = tablet(FakeAdb([]))
        quiet.adb = lambda *args, **options: replies.pop(0)
        with self.assertRaisesRegex(bench_android.Stray, "before stroke: no window has focus"):
            quiet.require_focus(APP, "before stroke")
        self.assertEqual(replies, [])


class MeasureTest(unittest.TestCase):
    entry = {"app_id": APP, "uid": UID, "label": "main", "controls": CONTROLS}

    def test_the_launch_screenshot_comes_before_the_first_input_and_every_input_is_guarded(self):
        adb = FakeAdb([])
        with tempfile.TemporaryDirectory() as directory:
            steps, size = bench_android.measure(tablet(adb), self.entry, directory, 180)
            self.assertTrue((Path(directory) / "launch.png").is_file())
            self.assertTrue((Path(directory) / "menu.png").is_file())
        self.assertEqual(size, (2880, 1800))
        self.assertEqual([step["id"] for step in steps], ["draw.pen", "ui.hover", "nav.pan", "ui.menu", "ui.size_slider", "layers.opacity"])
        injections = adb.commands("app_process")
        self.assertLess(adb.commands("screencap")[0], injections[0])
        for index in injections:
            self.assertIn("mCurrentFocus", " ".join(adb.calls[index - 1]))
            self.assertIn("mCurrentFocus", " ".join(adb.calls[index + 1]))
        self.assertEqual(adb.commands("--timestats -enable")[0], adb.commands("--timestats -clear")[0] - 1)

    def test_steps_carry_the_marks_window_and_reported_metrics(self):
        with tempfile.TemporaryDirectory() as directory:
            steps, _ = bench_android.measure(tablet(FakeAdb([])), self.entry, directory, 180)
        pen, menu = steps[0], steps[3]
        self.assertEqual((pen["begin_ns"], pen["end_ns"], pen["status"]), (1_000_000_000, 6_000_000_000, "ok"))
        self.assertEqual(pen["reported"]["fps"]["samples"], [[40, 5000.0]])
        self.assertNotIn("fps", menu["reported"])

    def test_only_the_chosen_journeys_are_measured(self):
        with tempfile.TemporaryDirectory() as directory:
            steps, _ = bench_android.measure(tablet(FakeAdb([])), self.entry, directory, 180, ["ui.menu"])
        self.assertEqual([step["id"] for step in steps], ["ui.menu"])

    def test_layer_opacity_is_dragged_over_eight_painted_layers(self):
        adb = FakeAdb([])
        with tempfile.TemporaryDirectory() as directory:
            steps, _ = bench_android.measure(tablet(adb), self.entry, directory, 180, ["layers.opacity"])
        inputs = [adb.calls[index][1].split()[4:] for index in adb.commands("app_process")][2:]
        self.assertEqual(inputs[0][0], "swipe")
        self.assertEqual([next(word for word in ("layer", "stroke") if word in words) for words in inputs[1:16]], ["stroke"] + ["layer", "stroke"] * 7)
        self.assertEqual([words[0] for words in inputs[16:]], ["tap", "tap", "swipe", "drag", "drag", "drag"])
        self.assertEqual(steps[0]["reported"]["fps"]["samples"], [[40, 5000.0]] * 3)
        self.assertEqual(steps[0]["reported"]["gap_longest_ms"]["samples"], [8] * 3)

    def test_a_slider_that_does_not_move_stops_before_it_is_measured(self):
        adb = FakeAdb([])
        adb.slides = False
        with tempfile.TemporaryDirectory() as directory, self.assertRaisesRegex(RuntimeError, "ui.size_slider did not move its thumb"):
            bench_android.measure(tablet(adb), self.entry, directory, 180, ["ui.size_slider"])
        self.assertEqual(adb.commands(" drag "), [])

    def test_a_launch_away_from_blank_paper_stops_before_any_input(self):
        adb = FakeAdb([], screens=[raw(1280, 800, GREY, [TOOLBAR])])
        with tempfile.TemporaryDirectory() as directory, self.assertRaisesRegex(RuntimeError, "blank paper"):
            bench_android.measure(tablet(adb), self.entry, directory, 180)
        self.assertEqual(adb.commands("app_process"), [])


class PrepareTest(unittest.TestCase):
    entry = {"app_id": APP, "uid": UID, "label": "main"}
    gallery = raw(1280, 800, GREY, [TOOLBAR])

    def test_a_drawing_already_on_paper_is_kept_without_input(self):
        adb = FakeAdb([])
        bench_android.prepare(tablet(adb), self.entry, 180)
        self.assertEqual(adb.commands("app_process"), [])
        self.assertIn(f"run-as {APP} sh -c 'rm -rf files/capy-bench-start && cp -a files/capy-bench files/capy-bench-start'", adb.calls[-1])
        self.assertIn(f"--es capy_storage_dir /data/user/0/{APP}/files/capy-bench", adb.calls[adb.commands("am start")[0]][1])

    def test_a_launch_cover_is_waited_out(self):
        adb = FakeAdb([], screens=[COVER, COVER, DISSOLVE])
        bench_android.prepare(tablet(adb), self.entry, 180)
        self.assertEqual(adb.commands("app_process"), [])
        self.assertEqual(len(adb.commands("am start")), 1)

    def test_an_app_that_opens_elsewhere_creates_a_drawing_then_reopens_it_on_paper(self):
        adb = FakeAdb([], screens=[self.gallery, TABLET])
        bench_android.prepare(tablet(adb), self.entry, 180)
        new, create = (adb.calls[index][1] for index in adb.commands("app_process"))
        self.assertTrue(new.endswith("AndroidPenMotion 0 0 0 0 new"))
        self.assertTrue(create.endswith("AndroidTouchMotion tap 980 640"))
        self.assertEqual(len(adb.commands("am start")), 2)
        emptied, kept = adb.commands("run-as")
        self.assertLess(emptied, adb.commands("am start")[0])
        self.assertLess(adb.commands("am start")[1], kept)

    def test_a_new_drawing_that_does_not_reopen_on_paper_stops_the_run(self):
        adb = FakeAdb([], screens=[self.gallery, self.gallery])
        with self.assertRaisesRegex(RuntimeError, "did not reopen"):
            bench_android.prepare(tablet(adb), self.entry, 180)
        self.assertEqual(adb.commands("cp -a"), [])


class SessionTest(unittest.TestCase):
    def record(self, directory, keep=False):
        entries = {label: {"label": label, "app_id": f"{OTHER}_{label}", "apk": f"/x/{label}.apk", "apk_sha256": "ab" * 32, "commit": "c" * 40}
                   for label in ("a", "b")}
        return {"device": "huion", "entries": entries, "dex": "/x/classes.dex", "keep_installed": keep, "journeys": list(bench_android.JOURNEYS.values()),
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
            self.assertIn("gap_longest_ms", summary["devices"]["huion"]["steps"]["draw.pen"]["metrics"])
            self.assertIn("draw.pen", bench_analyze.format_table(summary))

    def test_every_pass_starts_from_the_storage_kept_after_warm_up(self):
        adb = self.adb_for()
        with tempfile.TemporaryDirectory() as directory:
            self.run_session(adb, self.record(directory), Path(directory) / "huion")
        storage = [" ".join(adb.calls[index]) for index in adb.commands("cp -a")]
        self.assertEqual([("capy-bench-start &&" in command, command.split()[2]) for command in storage],
                         [(True, f"{OTHER}_a"), (True, f"{OTHER}_b"), (False, f"{OTHER}_a"), (False, f"{OTHER}_b")])
        launches = adb.commands("am start")
        for restore in adb.commands("cp -a")[2:]:
            self.assertTrue(any(restore < launch for launch in launches))

    def test_timestats_are_enabled_and_own_apps_removed_when_a_run_stops(self):
        adb = self.adb_for(["com.android.chrome"] * 10)
        with tempfile.TemporaryDirectory() as directory, self.assertRaises(bench_android.Stray):
            self.run_session(adb, self.record(directory), Path(directory) / "huion")
        self.assertEqual(adb.commands("app_process"), [])
        self.assertIn("--timestats -enable", " ".join(adb.calls[adb.commands("--timestats -enable")[-1]]))
        self.assertGreater(adb.commands("--timestats -enable")[-1], adb.commands("am start")[0])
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

package art.capycanvas

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.content.pm.ActivityInfo
import android.graphics.BitmapFactory
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.WindowManager
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.LockSupport
import kotlin.math.*

/** Release-optimized, opt-in photo/brush benchmark. All document state belongs
 * to a fresh workspace. Input traverses Android's normal stylus dispatcher.
 * Submitted/completed updates are deliberately not called displayed frames. */
class BrushBenchmarkInstrumentation : Instrumentation() {
    private lateinit var arguments: Bundle
    override fun onCreate(arguments: Bundle?) {
        super.onCreate(arguments)
        this.arguments = arguments ?: Bundle()
        start()
    }

    override fun onStart() {
        val result = Bundle()
        var activity: MainActivity? = null
        var output: File? = null
        var label = "unknown"
        var captureFailure: (() -> Unit)? = null
        val samplingMemory = java.util.concurrent.atomic.AtomicBoolean(true)
        var memorySampler: Thread? = null
        try {
            val setupStages = JSONArray()
            fun stage(name: String) {
                setupStages.put(obj("stage" to name, "ns" to System.nanoTime(), "boot_ns" to SystemClock.elapsedRealtimeNanos()))
                sendStatus(0, Bundle().apply { putString("stream", "BRUSH_STAGE $name\n") })
            }
            stage("starting")
            check(arguments.getString("brushBenchmark") == "true") { "Opt in with -e brushBenchmark true" }
            check(!BuildConfig.DEBUG) { "Use the benchmark build" }
            label = arguments.getString("label") ?: error("A report label is required")
            check(label.matches(Regex("[a-zA-Z0-9_-]+")))
            val preset = arguments.getString("preset", "1")!!.toInt()
            val size = arguments.getString("brushSize", "1000")!!.toDouble()
            val strength = arguments.getString("strength")?.toDouble()
            val opacity = arguments.getString("opacity")?.toDouble()
            val tilt = arguments.getString("tilt")?.toFloat()
            val smoothing = arguments.getString("smoothing")?.toDouble()
            val taper = arguments.getString("taper")?.split(":")
            check(strength == null || strength in 0.0..1.0)
            check(opacity == null || opacity in 0.0..1.0)
            check(smoothing == null || smoothing in 0.0..1.0)
            check(taper == null || taper.size in 3..4 && taper[0] in listOf("fixed", "proportional"))
            check(tilt == null || tilt in 0f..1.57f)
            val duration = arguments.getString("durationMs", "10000")!!.toInt()
            val repeats = arguments.getString("repeats", "3")!!.toInt()
            val memorySnapshots = arguments.getString("memorySnapshots") == "true"
            val memoryIdleMs = arguments.getString("memoryIdleMs", "0")!!.toLong()
            check(memoryIdleMs in 0L..120000L && (memoryIdleMs == 0L || memorySnapshots))
            val mode = arguments.getString("mode", "constant")!!
            val visualBackground = mode == "visual" || arguments.getString("visualBackground") == "true"
            val prediction = arguments.getString("prediction", "true") == "true"
            val statsPanel = arguments.getString("statsPanel", "false") == "true"
            val colorMode = arguments.getString("colorMode", "full_color")!!
            check(colorMode in listOf("full_color", "grayscale", "two_tone"))
            val workload = arguments.getString("workload", "ordinary")!!
            val effectRadius = arguments.getString("effectRadius", "8")!!.toDouble()
            check(workload in listOf("ordinary", "clipped", "blurred-base", "objects", "objects-effects"))
            val objectWorkload = workload.startsWith("objects")
            check(effectRadius > 0 && effectRadius <= 85)
            val colorBeforeStrokes = arguments.getString("colorBeforeStrokes", "false") == "true"
            val speed = arguments.getString("speed", "1")!!.toDouble()
            val blending = arguments.getString("blending")
            check(blending == null || blending in listOf("linear", "perceptual"))
            check(duration in 1000..60000 && repeats in 1..100)
            check(mode in listOf("constant", "straight", "zigzag", "pressure", "tilt", "stationary", "lifts", "pauses", "visual", "pinch", "settle", "object-affine", "vector", "coverage"))
            val coverageMinAvailableMiB = arguments.getString("coverageMinAvailableMiB", "1024")!!.toInt()
            val coverageMaxStripes = arguments.getString("coverageMaxStripes", "32")!!.toInt()
            check(coverageMinAvailableMiB in 512..8192 && coverageMaxStripes in 1..32)
            check(mode != "coverage" || (preset == 12 && memorySnapshots && repeats == 1 && size in 256.0..1024.0))
            check(mode != "object-affine" || objectWorkload)
            val pauseMs = arguments.getString("pauseMs", "100")!!.toInt()
            val contactMs = arguments.getString("contactMs", "100")!!.toInt()
            val settleDelayMs = arguments.getString("settleDelayMs", "0")!!.toInt()
            check(settleDelayMs in 0..10000)
            check(pauseMs in 5..5000 && pauseMs % 5 == 0)
            check(contactMs in 5..10000 && contactMs % 5 == 0)
            val contactSamples = contactMs / 5
            val contactCycle = contactSamples + pauseMs / 5
            check(mode != "pauses" || duration % (contactCycle * 5) == 0)
            output = File(targetContext.getExternalFilesDir(null), "brush-benchmark").apply { mkdirs() }
            val root = File(targetContext.cacheDir, "brush-benchmark-$label-${System.nanoTime()}")
            AppStorage.directoryForTest = root
            DocumentController.nativeFileJobsForTest = true
            val source = arguments.getString("photo", "/data/local/tmp/capy-brush-photo.jpg")!!
            check(source.matches(Regex("/data/local/tmp/[a-zA-Z0-9_.-]+\\.(jpg|capy)")))
            val authoredFixture = source.endsWith(".capy")
            check(!authoredFixture || (arguments.containsKey("width") && arguments.containsKey("height")))
            val pinchPhoto = if (mode == "pinch" && !objectWorkload) File(targetContext.getExternalFilesDir(null), "photo.capy").takeIf { it.isFile } else null
            val photo = pinchPhoto ?: File(targetContext.filesDir, "brush-benchmark-${File(source).name}")
            if (pinchPhoto == null) ParcelFileDescriptor.AutoCloseInputStream(
                uiAutomation.executeShellCommand("cat $source")
            ).use { input -> photo.outputStream().use { input.copyTo(it) } }
            check(photo.length() > if (authoredFixture) 0 else 1_000_000)
            val photoDimensions = if (authoredFixture) null else BitmapFactory.Options().apply { inJustDecodeBounds = true }
                .also { BitmapFactory.decodeFile(photo.path, it) }
            val photoWidth = arguments.getString("width")?.toInt() ?: photoDimensions!!.outWidth
            val photoHeight = arguments.getString("height")?.toInt() ?: photoDimensions!!.outHeight
            check(photoWidth > 0 && photoHeight > 0)
            stage("photo-staged")
            activity = startActivitySync(Intent(targetContext, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)) as MainActivity
            stage("activity-started")
            val active = activity
            runOnMainSync {
                active.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                // Keep the fixed trajectory and fit zoom comparable regardless
                // of how the tablet is held. This applies only to this activity.
                active.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            }
            val host = active.host
            val waitForWarmup = arguments.getString("waitForWarmup") == "true"
            val warmupIdleMs = arguments.getString("warmupIdleMs")?.toLong() ?: 0L.takeIf { waitForWarmup }
            fun <T> native(block: (Long) -> T): T = runBlocking { host.withNative(block) }
            fun waitFor(condition: () -> Boolean) {
                val deadline = SystemClock.uptimeMillis() + 600_000
                while (!condition()) {
                    check(host.failure == null) { host.failure!! }
                    check(host.actionError == null) { host.actionError!! }
                    if (SystemClock.uptimeMillis() >= deadline) {
                        var focused = false
                        runOnMainSync {
                            focused = active.window.decorView.hasWindowFocus()
                            File(output, "$label-failed-state.json").writeText(obj(
                                "focused" to focused, "snapshot" to host.snapshot,
                                "surface_origin" to JSONArray(listOf(host.surfaceOrigin.x, host.surfaceOrigin.y))
                            ).toString(2))
                        }
                        if (focused) uiAutomation.takeScreenshot()?.let { bitmap ->
                            File(output, "$label-failed.png").outputStream().use { bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
                            bitmap.recycle()
                        }
                    }
                    check(SystemClock.uptimeMillis() < deadline) { "Timed out waiting for brush benchmark" }
                    SystemClock.sleep(20)
                }
            }
            fun snapshot(): JSONObject {
                native { Unit } // Drain prior owner work and its main-thread publication.
                var value = JSONObject()
                runOnMainSync { value = JSONObject(host.snapshot!!.toString()) }
                return value
            }
            fun state(): JSONObject = snapshot().getJSONObject("state")
            fun display(): JSONObject = native { JSONObject(Native.displayStatus(it)) }
            fun stats(): JSONObject = native { JSONObject(Native.query(it, obj("type" to "renderer_stats").toString())) }
            fun action(value: JSONObject) {
                runOnMainSync { host.dispatch(value) }
                native { Unit }
                check(host.actionError == null) { host.actionError!! }
            }
            fun invoke(command: String) = action(obj("type" to "invoke", "command" to command))
            fun applyTaper() = taper?.let { t ->
                val lengths = if (t[0] == "fixed") "widths" else "share"
                invoke("taper_${t[0]}")
                action(obj("type" to "set_tool_setting", "id" to "taper_start_$lengths", "value" to t[1].toDouble()))
                action(obj("type" to "set_tool_setting", "id" to "taper_end_$lengths", "value" to t[2].toDouble()))
                t.getOrNull(3)?.let { action(obj("type" to "set_tool_setting", "id" to "taper_pointiness", "value" to it.toDouble())) }
            }
            fun enabledCommand(id: String): Boolean {
                val commands = state().getJSONArray("commands")
                return (0 until commands.length()).any { commands.getJSONObject(it).let { command ->
                    command.getString("id") == id && command.getBoolean("enabled")
                } }
            }
            fun undoStroke() {
                val before = if (preset == 64) state().getJSONObject("document_file").getLong("revision") else 0L
                invoke("undo")
                if (preset == 64) {
                    waitFor { state().getJSONObject("document_file").getLong("revision") > before && !native { Native.renderingPending(it) } }
                    check(enabledCommand("liquify_reset")) { "Undo must retain the predeformed Reconstruct session" }
                }
            }
            fun report(reset: Boolean): JSONObject {
                val done = CountDownLatch(1)
                var value = JSONObject()
                host.measurements(reset) { value = it; done.countDown() }
                check(done.await(30, TimeUnit.SECONDS))
                return value
            }
            fun resources(): JSONObject = obj("boot_ns" to SystemClock.elapsedRealtimeNanos(),
                "gpu" to native { org.json.JSONTokener(Native.rendererMemory(it)).nextValue() },
                "meminfo" to File("/proc/meminfo").readText(),
                "process_status" to File("/proc/self/status").readText(),
                "process_pss_kib" to android.os.Debug.getPss(),
                "process_mappings" to File("/proc/self/maps").useLines { it.count() })
            captureFailure = {
                File(output, "$label-failure-state.json").writeText(obj(
                    "failure" to host.failure, "action_error" to host.actionError,
                    "snapshot" to host.snapshot, "meminfo" to File("/proc/meminfo").readText(),
                    "process_status" to File("/proc/self/status").readText()
                ).toString(2))
                File(output, "$label-failure-measurements.json").writeText(report(false).toString())
                runBlocking {
                    kotlinx.coroutines.withTimeout(30_000) {
                        host.withNative { handle ->
                            File(output, "$label-failure-gpu.json").writeText(obj(
                                "display" to JSONObject(Native.displayStatus(handle)),
                                "completions" to JSONArray(Native.completionTimings(handle, false)),
                                "memory" to org.json.JSONTokener(Native.rendererMemory(handle)).nextValue()
                            ).toString())
                        }
                    }
                }
            }
            waitFor { host.snapshot?.optBoolean(if (warmupIdleMs == null) "shaders_ready" else "brush_ready") == true &&
                host.workspaceManager?.optBoolean("ready") == true && host.workspaceManager?.optBoolean("busy") == false }
            stage("workspace-ready")
            val coldSetupBegin = System.nanoTime()
            if (objectWorkload) {
                report(true)
                native { Native.completionTimings(it, true) }
            }
            if (memorySnapshots) {
                val memoryFile = File(output, "$label-memory.jsonl")
                memoryFile.writeText("")
                memorySampler = Thread {
                    try {
                        while (samplingMemory.get()) {
                            memoryFile.appendText(resources().put("process_pss_kib", android.os.Debug.getPss()).toString() + "\n")
                            Thread.sleep(100)
                        }
                    } catch (_: InterruptedException) { }
                }.apply { isDaemon = true; start() }
            }
            val task = native { h ->
                Native.dispatch(h, obj("type" to "invoke", "command" to "open_document").toString())
                val s = JSONObject(Native.snapshot(h)!!).getJSONObject("state")
                val request = s.array("requests").objects().first { it.getJSONObject("kind").optString("type") == "document" }
                val f = s.getJSONObject("document_file")
                Native.projectTask(h, request.getInt("id"), "null", f.getLong("epoch"), f.getLong("revision"))
            }
            try {
                Native.projectWork(task, ParcelFileDescriptor.open(photo, ParcelFileDescriptor.MODE_READ_ONLY).detachFd(), "")
                native { Native.projectAdopt(it, task, "null") }
            } finally { Native.projectFree(task) }
            stage("photo-adopted")
            runOnMainSync { host.documentChanged() }
            waitFor { host.snapshot?.optBoolean(if (warmupIdleMs == null) "shaders_ready" else "brush_ready") == true &&
                host.snapshot?.getJSONObject("state")?.array("tabs")?.objects()?.any {
                    it.optBoolean("active") && it.optInt("width") == photoWidth && it.optInt("height") == photoHeight
                } == true }
            stage("photo-ready")
            blending?.let {
                val command = "blend_$blending"
                invoke(command)
                check(state().array("commands").objects().filter {
                    it.getString("id") in listOf("blend_linear", "blend_perceptual") && it.optBoolean("selected")
                }.map { it.getString("id") } == listOf(command))
            }
            if (statsPanel) {
                action(obj("type" to "customize", "action" to obj("type" to "set_panel_visible", "panel" to "stats", "visible" to true)))
                val group = snapshot().getJSONObject("layout")
                    .array("groups").objects().first { "stats" in it.array("panels").values() }.getInt("id")
                action(obj("type" to "customize", "action" to obj("type" to "set_column_collapsed", "group" to group, "collapsed" to false)))
                action(obj("type" to "select_panel_tab", "group" to group, "panel" to "stats"))
            }
            for (layer in state().array("layers").objects().filter { it.optString("label") == "Paper" })
                action(obj("type" to "set_layer_visibility", "id" to layer.getLong("id"), "visible" to visualBackground))
            if (visualBackground) for (layer in state().array("layers").objects().filter { it.optString("label") == "Photo" })
                action(obj("type" to "set_layer_visibility", "id" to layer.getLong("id"), "visible" to false))
            val photoLayers = arguments.getString("photoLayers", "1")!!.toInt()
            check(photoLayers in 1..32)
            check(!objectWorkload || (authoredFixture && photoLayers == 2))
            if (photoLayers > 1 && !objectWorkload) {
                val id = state().array("layers").objects().first { it.optString("label") == "Photo" }.getLong("id")
                action(obj("type" to "select_layer", "id" to id))
                repeat(photoLayers - 1) {
                    action(obj("type" to "layer", "action" to obj("op" to "duplicate_selected")))
                    action(obj("type" to "set_layer_opacity", "opacity" to .35))
                }
            }
            val paintLayerName = arguments.getString("paintLayerName")
            if (paintLayerName == null) invoke("add_layer")
            else action(obj("type" to "select_layer", "id" to state().array("layers").objects().single { it.optString("label") == paintLayerName }.getLong("id")))
            if (colorMode != "full_color") {
                action(obj("type" to "layer", "action" to obj("op" to "color_mode",
                    "id" to state().getJSONObject("layer_tools").getJSONObject("editing_layer").getLong("id"),
                    "epoch" to state().getJSONObject("document_file").getLong("epoch"), "mode" to colorMode)))
                waitFor { !native { Native.renderingPending(it) } }
            }
            val paintLayerIndex = arguments.getString("paintLayerIndex", "0")!!.toInt()
            check(paintLayerIndex in 0 until photoLayers)
            val insertedPaintIndex = state().array("layers").objects().indexOfFirst { it.getBoolean("selected") }
            check(insertedPaintIndex >= 0)
            if (paintLayerName == null) {
                repeat((insertedPaintIndex - paintLayerIndex).coerceAtLeast(0)) { invoke("raise_layer") }
                repeat((paintLayerIndex - insertedPaintIndex).coerceAtLeast(0)) { invoke("lower_layer") }
            }
            var attachmentFixture: JSONObject? = null
            var liveFilterFixture: JSONObject? = null
            val liveFilter = arguments.getString("liveFilter", "")!!
            if (liveFilter.isNotEmpty()) {
                check(workload == "ordinary" && mode != "pinch")
                val paint = state().getJSONObject("layer_properties").getLong("layer")
                action(obj("type" to "effect", "action" to obj("op" to "insert", "effect" to liveFilter)))
                stage("live-filter-inserted")
                val filter = state().getJSONObject("layer_properties").getLong("layer")
                val values = JSONObject(arguments.getString("liveFilterValues", "{}")!!)
                for (key in values.keys()) action(obj("type" to "effect", "action" to obj("op" to "set",
                    "layer" to filter, "key" to key, "value" to values.getJSONObject(key))))
                stage("live-filter-values")
                val observed = JSONObject()
                val controls = state().getJSONObject("layer_properties").array("controls").objects()
                for (key in values.keys()) observed.put(key, controls.single { it.getString("key") == key }.getJSONObject("value"))
                val disabled = arguments.getString("liveFilterDisabled", "false") == "true"
                action(obj("type" to "set_layer_visibility", "id" to filter, "visible" to !disabled))
                action(obj("type" to "layer", "action" to obj("op" to "attach_effect", "id" to filter, "owner" to paint)))
                action(obj("type" to "select_layer", "id" to paint))
                stage("live-filter-attached")
                liveFilterFixture = obj("paint" to paint, "effect" to filter, "effect_id" to liveFilter,
                    "disabled" to disabled, "values" to observed)
            }
            if (workload in listOf("clipped", "blurred-base")) {
                check(photoLayers == 1 && paintLayerIndex == 0 && mode != "pinch")
                val paint = state().getJSONObject("layer_properties").getLong("layer")
                val base = state().array("layers").objects().single { it.optString("label") == "Photo" }.getLong("id")
                var effect: Long? = null
                var radius: Double? = null
                if (workload == "blurred-base") {
                    action(obj("type" to "select_layer", "id" to base))
                    action(obj("type" to "effect", "action" to obj("op" to "insert", "effect" to "gaussian_blur")))
                    effect = state().getJSONObject("layer_properties").getLong("layer")
                    action(obj("type" to "effect", "action" to obj("op" to "set", "layer" to effect,
                        "key" to "sigma", "value" to obj("kind" to "number", "value" to effectRadius))))
                    radius = state().getJSONObject("layer_properties").array("controls").objects()
                        .single { it.getString("key") == "sigma" }.getJSONObject("value").getDouble("value")
                    action(obj("type" to "layer", "action" to obj("op" to "attach_effect", "id" to effect, "owner" to base)))
                }
                action(obj("type" to "select_layer", "id" to paint))
                action(obj("type" to "layer", "action" to obj("op" to "clip", "id" to paint, "value" to true)))
                attachmentFixture = obj("paint" to paint, "base" to base, "effect" to effect,
                    "effect_id" to if (effect == null) null else "gaussian_blur", "sigma" to radius)
            }
            var objectFixture: JSONArray? = null
            if (objectWorkload) {
                objectFixture = native { JSONArray(Native.imageObjects(it)) }
                val imageCount = arguments.getString("imageCount", "4")!!.toInt()
                val sharedImages = arguments.getString("imageSources", "shared") == "shared"
                check(objectFixture.length() == imageCount)
                check(objectFixture.objects().map { it.getString("image") }.toSet().size == if (sharedImages) 1 else imageCount)
                check(objectFixture.objects().map { it.getInt("source_owner") }.toSet().size == if (sharedImages) 1 else imageCount)
                check(objectFixture.objects().all { it.getBoolean("paint_base_image_shared") == sharedImages && it.getBoolean("paint_base_source_shared") == sharedImages })
                if (workload == "objects-effects") {
                    val paint = state().getJSONObject("layer_properties").getLong("layer")
                    val owner = state().array("layers").objects().single { it.optString("label") == "Images" }.getLong("id")
                    action(obj("type" to "select_layer", "id" to owner))
                    action(obj("type" to "effect", "action" to obj("op" to "insert", "effect" to "gaussian_blur")))
                    val effect = state().getJSONObject("layer_properties").getLong("layer")
                    action(obj("type" to "effect", "action" to obj("op" to "set", "layer" to effect,
                        "key" to "sigma", "value" to obj("kind" to "number", "value" to effectRadius))))
                    action(obj("type" to "layer", "action" to obj("op" to "attach_effect", "id" to effect, "owner" to owner)))
                    action(obj("type" to "select_layer", "id" to paint))
                }
            }
            invoke("fit_canvas")
            arguments.getString("zoom")?.toDouble()?.let { requested ->
                check(requested in .01..8.0)
                val camera = state().getJSONObject("camera")
                val area = camera.getJSONArray("work_area")
                val cx = area.getDouble(0) + area.getDouble(2) / 2
                val cy = area.getDouble(1) + area.getDouble(3) / 2
                runOnMainSync { host.scroll(cx.toFloat(), cy.toFloat(), 0f,
                    (ln(camera.getDouble("zoom") / requested) / .0015 / 40).toFloat(), true, false) }
                native { Unit }
                waitFor { abs(state().getJSONObject("camera").getDouble("zoom") - requested) < .001 }
            }
            if (waitForWarmup) waitFor { host.snapshot?.optBoolean("shaders_ready") == true }
            warmupIdleMs?.let { check(it in 0..120_000); SystemClock.sleep(it) }
            fun prepared(change: JSONObject): JSONObject {
                val began = System.nanoTime()
                val window = 2_000_000_000L
                val frames = java.util.concurrent.ConcurrentLinkedQueue<Long>()
                val sampling = java.util.concurrent.atomic.AtomicBoolean(true)
                val callback = object : android.view.Choreographer.FrameCallback {
                    override fun doFrame(frameTimeNanos: Long) {
                        frames.add(System.nanoTime())
                        if (sampling.get()) android.view.Choreographer.getInstance().postFrameCallback(this)
                    }
                }
                runOnMainSync { android.view.Choreographer.getInstance().postFrameCallback(callback) }
                action(change)
                val owner = mutableListOf<Double>()
                val ownerSamples = JSONArray()
                var ready: Long? = null
                while (ready == null || System.nanoTime() - began < window) {
                    check(host.failure == null) { host.failure!! }
                    check(System.nanoTime() - began < 600_000_000_000L) { "Timed out waiting for brush preparation" }
                    if (ready == null && host.snapshot?.optBoolean("brush_ready") == true) ready = System.nanoTime()
                    val probe = System.nanoTime()
                    native { Unit }
                    val latency = (System.nanoTime() - probe) / 1e6
                    if (ready == null) owner += latency
                    if (probe - began < window) ownerSamples.put(JSONArray(listOf((probe - began) / 1e6, latency)))
                    SystemClock.sleep(16)
                }
                sampling.set(false)
                val times = frames.toList()
                val gaps = times.zipWithNext { a, b -> (b - a) / 1e6 }.sorted()
                val windowFrames = JSONArray(times.filter { it - began < window }.map { (it - began) / 1e6 })
                fun percentile(values: List<Double>, p: Double) = if (values.isEmpty()) 0.0 else values[min(values.size - 1, (values.size * p).toInt())]
                val sortedOwner = owner.sorted()
                return obj("selected_ns" to began, "ready_ns" to ready!!, "ready_ms" to (ready!! - began) / 1e6,
                    "ui_frames" to times.size, "ui_frame_gap_p50_ms" to percentile(gaps, .5),
                    "ui_frame_gap_p99_ms" to percentile(gaps, .99), "ui_frame_gap_max_ms" to (gaps.lastOrNull() ?: 0.0),
                    "owner_samples" to owner.size, "owner_latency_p99_ms" to percentile(sortedOwner, .99),
                    "owner_latency_max_ms" to (sortedOwner.lastOrNull() ?: 0.0),
                    "window_ms" to window / 1e6, "window_frame_ms" to windowFrames, "window_owner_ms" to ownerSamples)
            }
            val brushProbes = JSONArray()
            arguments.getString("probePresets")?.split(",")?.forEach { id ->
                val complete = host.snapshot?.optBoolean("shaders_ready") == true
                brushProbes.put(prepared(obj("type" to "select_brush", "id" to id.toInt()))
                    .put("preset", id.toInt()).put("shaders_complete_at_selection", complete)
                    .put("shaders_complete_at_ready", host.snapshot?.optBoolean("shaders_ready") == true))
            }
            val shadersCompleteAtSelection = host.snapshot?.optBoolean("shaders_ready") == true
            val selection = prepared(obj("type" to "select_brush", "id" to preset))
            val brushSelectedNs = selection.getLong("selected_ns")
            val brushReadyNs = selection.getLong("ready_ns")
            if (state().getJSONObject("brush").getString("tool") in setOf("clone", "heal", "spot_heal")) invoke("use_reference_below")
            val sizeIdleMs = arguments.getString("sizeIdleMs")?.toLong() ?: 0L
            check(sizeIdleMs in 0..120_000)
            SystemClock.sleep(sizeIdleMs)
            val sizePreparation = prepared(obj("type" to "set_brush_size", "value" to size))
            strength?.let { action(obj("type" to "set_brush_strength", "value" to it)) }
            opacity?.let { action(obj("type" to "set_brush_opacity", "value" to it)) }
            smoothing?.let { action(obj("type" to "set_tool_setting", "id" to "smoothing_strength", "value" to it)) }
            applyTaper()
            arguments.getString("paintLoad")?.let {
                val load = it.toDouble()
                check(load in 0.0..1.0)
                action(obj("type" to "set_tool_setting", "id" to "bristle_load", "value" to load))
            }
            val settings = state().getJSONObject("settings")
                .put("feedback", prediction).put("platform_prediction", false)
                .put("prediction_ms", arguments.getString("horizon")?.toInt() ?: 16)
            arguments.getString("theme")?.let { check(it in listOf("light", "dark")); settings.put("theme", it) }
            if (visualBackground) settings.put("cursor_shape", "none").put("brush_outline", "never")
            action(obj("type" to "restore_settings", "settings" to settings))
            SystemClock.sleep(1500)
            waitFor { host.snapshot?.optBoolean("brush_ready") == true }
            waitFor {
                val viewport = state().getJSONObject("camera").getJSONArray("viewport")
                viewport.getInt(0) > viewport.getInt(1)
            }
            waitFor { !native { Native.renderingPending(it) } }
            stage("composition-ready")
            val initial = state()
            check(abs(initial.getJSONObject("brush").getDouble("diameter") - size) < .01)
            val camera = initial.getJSONObject("camera")
            val area = camera.getJSONArray("work_area")
            val cx = area.getDouble(0) + area.getDouble(2) / 2
            val cy = area.getDouble(1) + area.getDouble(3) / 2
            val rx = min(arguments.getString("radiusX", "520")!!.toDouble(), area.getDouble(2) * .45)
            val ry = min(arguments.getString("radiusY", "299")!!.toDouble(), area.getDouble(3) * .45)
            val coverageRows = ceil(photoHeight / size).toInt()
            var coverageRow = 0
            val sampleInterval = 5_000_000L
            if (mode == "pinch") {
                runPinchBenchmark(this, arguments, host, output, label, cx, cy)
                result.putString("stream", "PINCH_COMPLETE $label\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            if (mode == "vector") {
                check(authoredFixture && paintLayerName == "Ink")
                runVectorBenchmark(this, arguments, host, output, label, photo)
                result.putString("stream", "\nVECTOR_COMPLETE $label\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            fun stroke(milliseconds: Int, kind: String = mode): JSONObject {
                val properties = arrayOf(MotionEvent.PointerProperties().apply { id = 7; toolType = MotionEvent.TOOL_TYPE_STYLUS })
                val coords = arrayOf(MotionEvent.PointerCoords())
                val begun = System.nanoTime()
                val boot = SystemClock.elapsedRealtimeNanos()
                var down = SystemClock.uptimeMillis()
                val delivered = JSONArray()
                val active = JSONArray()
                if (kind == "object-affine") {
                    val objectValue = checkNotNull(objectFixture).getJSONObject(0)
                    val original = objectValue.getJSONArray("affine")
                    val edits = JSONArray()
                    native { Native.beginObjectMotion(it, JSONArray(listOf(objectValue.getString("id"))).toString()) }
                    val determinant = original.getDouble(0) * original.getDouble(3) - original.getDouble(1) * original.getDouble(2)
                    val inverse = doubleArrayOf(original.getDouble(3) / determinant, -original.getDouble(1) / determinant,
                        -original.getDouble(2) / determinant, original.getDouble(0) / determinant)
                    var due = begun
                    while (System.nanoTime() - begun < milliseconds * 1_000_000L) {
                        val delay = due - System.nanoTime()
                        if (delay > 0) LockSupport.parkNanos(delay)
                        val sent = System.nanoTime()
                        val angle = (sent - begun) / 1e9 * speed * 2 * PI
                        val rotation = .12 * sin(angle)
                        val scale = 1 + .12 * cos(angle)
                        val c = scale * cos(rotation)
                        val s = scale * sin(rotation)
                        val a = original.getDouble(0) * c + original.getDouble(2) * s
                        val b = original.getDouble(1) * c + original.getDouble(3) * s
                        val d = original.getDouble(3) * c - original.getDouble(1) * s
                        val e = original.getDouble(2) * c - original.getDouble(0) * s
                        val extent = objectValue.getJSONArray("extent")
                        val px = extent.getDouble(0) / 2
                        val py = extent.getDouble(1) / 2
                        val tx = original.getDouble(4) + (original.getDouble(0) - a) * px + (original.getDouble(2) - e) * py + photoWidth * .05 * sin(angle)
                        val ty = original.getDouble(5) + (original.getDouble(1) - b) * px + (original.getDouble(3) - d) * py + photoHeight * .05 * cos(angle)
                        val ma = a * inverse[0] + e * inverse[1]
                        val mb = b * inverse[0] + d * inverse[1]
                        val mc = a * inverse[2] + e * inverse[3]
                        val md = b * inverse[2] + d * inverse[3]
                        val delta = JSONArray(listOf(ma, mb, mc, md,
                            tx - ma * original.getDouble(4) - mc * original.getDouble(5),
                            ty - mb * original.getDouble(4) - md * original.getDouble(5)))
                        val revision = native { Native.previewObjectMotion(it, delta.toString()) }
                        host.canvasChanged()
                        edits.put(JSONArray(listOf(sent, System.nanoTime(), revision)))
                        due = maxOf(due + sampleInterval, System.nanoTime() + sampleInterval)
                    }
                    val ended = System.nanoTime()
                    val endedBoot = SystemClock.elapsedRealtimeNanos()
                    native { Native.finishObjectMotion(it, true) }
                    host.documentChanged()
                    return obj("begin_ns" to begun, "begin_boot_ns" to boot, "end_ns" to ended,
                        "end_boot_ns" to endedBoot, "injected" to delivered, "object_edits" to edits)
                }
                var contactBegin = 0L
                val count = milliseconds / 5
                for (i in 0..count) {
                    val delay = begun + i * sampleInterval - System.nanoTime()
                    if (delay > 0) LockSupport.parkNanos(delay)
                    if (kind == "pauses" && (i == count || i % contactCycle > contactSamples)) continue
                    val t = (if (kind == "pauses") i / contactCycle * 2 * contactSamples + i % contactCycle else i) * .005
                    val progress = i.toDouble() / count
                    val angle = t * speed * 2 * PI
                    val lift = (kind == "lifts" && i > 0 && i % 40 == 0) || (kind == "pauses" && i % contactCycle == contactSamples)
                    val restart = (kind == "lifts" && i > 1 && i % 40 == 1) || (kind == "pauses" && i % contactCycle == 0)
                    val phase = if (i == count || lift) MotionEvent.ACTION_UP else if (i == 0 || restart) MotionEvent.ACTION_DOWN else MotionEvent.ACTION_MOVE
                    if (phase == MotionEvent.ACTION_DOWN) down = SystemClock.uptimeMillis()
                    coords[0].x = (cx + (if (kind == "stationary") 0.0 else rx * cos(angle))).toFloat() + host.surfaceOrigin.x
                    coords[0].y = (cy + (if (kind == "stationary") 0.0 else ry * sin(angle))).toFloat() + host.surfaceOrigin.y
                    if (kind == "straight") {
                        coords[0].x = (cx + rx * (2 * progress - 1)).toFloat() + host.surfaceOrigin.x
                        coords[0].y = cy.toFloat() + host.surfaceOrigin.y
                    }
                    if (kind == "zigzag") {
                        coords[0].x = (cx + rx * (1 - 4 * kotlin.math.abs(t * speed % 1 - .5))).toFloat() + host.surfaceOrigin.x
                        coords[0].y = (cy + ry * (2 * progress - 1)).toFloat() + host.surfaceOrigin.y
                    }
                    if (kind == "coverage") {
                        val translation = camera.getJSONArray("translation")
                        val start = size / 2
                        val x = start + (photoWidth - size) * progress
                        val y = photoHeight * (coverageRow + .5) / coverageRows
                        coords[0].x = (translation.getDouble(0) + x * camera.getDouble("zoom") + host.surfaceOrigin.x).toFloat()
                        coords[0].y = (translation.getDouble(1) + y * camera.getDouble("zoom") + host.surfaceOrigin.y).toFloat()
                    }
                    coords[0].pressure = if (phase == MotionEvent.ACTION_UP) 0f else if (kind == "pressure") (.55 + .45 * sin(t * 2 * PI)).toFloat() else 1f
                    coords[0].setAxisValue(MotionEvent.AXIS_TILT, tilt ?: if (kind == "tilt") .9f else 0f)
                    coords[0].orientation = if (tilt != null) (-PI/2).toFloat() else if (kind == "tilt") .5f else 0f
                    if (kind == "visual") {
                        coords[0].x = (cx - 560 + 1120 * progress).toFloat() + host.surfaceOrigin.x
                        coords[0].y = (cy + 140 * sin(progress * 3 * PI)).toFloat() + host.surfaceOrigin.y
                        coords[0].pressure = if (phase == MotionEvent.ACTION_UP) 0f else (.15 + .85 * sin(progress * PI)).toFloat()
                        coords[0].setAxisValue(MotionEvent.AXIS_TILT, (.8 * sin(progress * PI).pow(2)).toFloat())
                        coords[0].orientation = .5f
                    }
                    val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), phase, 1, properties, coords,
                        0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_STYLUS, 0)
                    val sent = System.nanoTime()
                    if (phase == MotionEvent.ACTION_DOWN) contactBegin = sent
                    if (phase == MotionEvent.ACTION_UP) active.put(JSONArray(listOf(contactBegin, sent)))
                    try { check(uiAutomation.injectInputEvent(event, false)) } finally { event.recycle() }
                    delivered.put(JSONArray(listOf(System.nanoTime(), phase, coords[0].pressure)))
                }
                return obj("begin_ns" to begun, "begin_boot_ns" to boot, "end_ns" to System.nanoTime(),
                    "end_boot_ns" to SystemClock.elapsedRealtimeNanos(), "injected" to delivered).also {
                    if (kind == "pauses") it.put("active_intervals_ns", active)
                }
            }
            // Erase actual paint along the replay path. Preparing a wider ink
            // stroke keeps the photo visible and avoids timing empty erasure.
            if (preset == 3) {
                action(obj("type" to "select_brush", "id" to 1))
                action(obj("type" to "set_brush_size", "value" to 2000))
                SystemClock.sleep(1000)
                waitFor { host.snapshot?.optBoolean("brush_ready") == true }
                stroke(2000, if (mode == "visual") "visual" else "constant")
                SystemClock.sleep(1500)
                action(obj("type" to "select_brush", "id" to 3))
                action(obj("type" to "set_brush_size", "value" to size))
                SystemClock.sleep(1000)
                waitFor { host.snapshot?.optBoolean("brush_ready") == true }
            }
            var reconstructFixture: JSONObject? = null
            if (preset == 64) {
                val before = state().getJSONObject("document_file").getLong("revision")
                prepared(obj("type" to "select_brush", "id" to 12))
                prepared(obj("type" to "set_brush_size", "value" to size))
                val seedDuration = maxOf(2000, duration)
                val motion = stroke(seedDuration, "constant")
                waitFor { state().getJSONObject("document_file").getLong("revision") > before }
                waitFor { !native { Native.renderingPending(it) } }
                val seeded = state().getJSONObject("document_file").getLong("revision")
                prepared(obj("type" to "select_brush", "id" to 64))
                prepared(obj("type" to "set_brush_size", "value" to size))
                strength?.let { action(obj("type" to "set_brush_strength", "value" to it)) }
                opacity?.let { action(obj("type" to "set_brush_opacity", "value" to it)) }
                smoothing?.let { action(obj("type" to "set_tool_setting", "id" to "smoothing_strength", "value" to it)) }
                applyTaper()
                waitFor { host.snapshot?.optBoolean("brush_ready") == true && !native { Native.renderingPending(it) } }
                check(enabledCommand("liquify_reset")) { "Reconstruct must start from a deformed session" }
                reconstructFixture = obj("seed_preset" to 12, "duration_ms" to seedDuration,
                    "before_revision" to before, "after_revision" to seeded, "pending" to false,
                    "session_ready" to true, "motion" to motion, "settled_ns" to System.nanoTime())
                stage("reconstruct-seeded")
            }
            val displayInfo = display()
            check(displayInfo.getString("present_mode") in listOf("SharedDemandRefresh", "Fifo"))
            File(output, "$label-info.json").writeText(obj("label" to label, "preset" to preset,
                "brush_probes" to brushProbes, "reconstruct_fixture" to reconstructFixture,
                "shaders_complete_at_selection" to shadersCompleteAtSelection,
                "shaders_complete_at_ready" to (host.snapshot?.optBoolean("shaders_ready") == true),
                "wait_for_warmup" to waitForWarmup,
                "warmup_idle_ms" to warmupIdleMs, "brush_selected_ns" to brushSelectedNs,
                "brush_ready_ns" to brushReadyNs, "brush_ready_ms" to (brushReadyNs - brushSelectedNs) / 1e6,
                "brush_preparation" to selection, "size_preparation" to sizePreparation, "size_idle_ms" to sizeIdleMs,
                "brush_size" to size, "mode" to mode, "prediction" to prediction, "speed" to speed,
                "visual_background" to visualBackground,
                "strength" to strength, "opacity" to opacity, "tilt" to tilt, "smoothing" to smoothing, "taper" to taper?.joinToString(":"),
                "orientation" to if (tilt != null) -PI/2 else if (mode == "tilt") .5 else 0.0,
                "memory_snapshots" to memorySnapshots,
                "stats_panel" to statsPanel,
                "color_mode" to colorMode, "workload" to workload, "attachment_fixture" to attachmentFixture,
                "object_fixture" to objectFixture,
                "live_filter_fixture" to liveFilterFixture,
                "color_before_strokes" to colorBeforeStrokes,
                "navigation_between_strokes" to (arguments.getString("navigationBetweenStrokes") == "true"),
                "navigation_settle_ms" to arguments.getString("navigationSettleMs", "750")!!.toInt(),
                "duration_ms" to duration, "repeats" to repeats, "interval_ns" to sampleInterval,
                "memory_idle_ms" to memoryIdleMs,
                "pause_ms" to pauseMs,
                "contact_ms" to contactMs,
                "coverage_min_available_mib" to coverageMinAvailableMiB,
                "coverage_max_stripes" to coverageMaxStripes,
                "settle_delay_ms" to settleDelayMs,
                "state" to state(), "display" to displayInfo, "resources" to resources(), "renderer" to stats(),
                "setup_stages" to setupStages,
                "center" to JSONArray(listOf(cx, cy)), "radii" to JSONArray(listOf(rx, ry))).toString(2))
            awaitBenchmarkRefreshPolicy(arguments, output, this, host, active.window.decorView)
            val unprimed = state().getJSONObject("document_file").getLong("revision")
            if (objectWorkload) {
                File(output, "$label-cold-setup.json").writeText(report(false)
                    .put("begin_ns", coldSetupBegin).put("end_ns", System.nanoTime())
                    .put("setup_stages", setupStages).put("renderer", stats())
                    .put("pending_composition", native { Native.renderingPending(it) })
                    .put("completions", native { JSONArray(Native.completionTimings(it, false)) }).toString())
            }
            val primeBefore = if (objectWorkload) stats() else null
            val primeDisplay = if (objectWorkload) display() else null
            if (objectWorkload || warmupIdleMs != null) {
                report(true)
                native { Native.completionTimings(it, true) }
            }
            val primeMotion = stroke(1500, if (mode == "object-affine") mode else "constant")
            val primeAfterInput = if (objectWorkload) display() else null
            SystemClock.sleep(1500)
            waitFor { state().getJSONObject("document_file").getLong("revision") > unprimed }
            waitFor { !native { Native.renderingPending(it) } }
            if (objectWorkload || warmupIdleMs != null) {
                File(output, "$label-prime.json").writeText(report(false)
                    .put("motion", primeMotion).put("renderer_before", primeBefore)
                    .put("renderer_after", stats()).put("display_before", primeDisplay)
                    .put("display_after_input", primeAfterInput).put("settled_ns", System.nanoTime())
                    .put("resources_after", resources())
                    .put("completions", native { JSONArray(Native.completionTimings(it, false)) }).toString())
            }
            undoStroke()
            SystemClock.sleep(1500)
            File(output, "$label-ready").writeText("ready")
            sendStatus(0, Bundle().apply { putString("stream", "BRUSH_READY $label\n") })
            if (arguments.getString("waitForTrace") == "true") waitFor { File(output, "$label-go").isFile }
            if (mode == "coverage") {
                val stripes = JSONArray()
                val geometricTiles = mutableSetOf<Pair<Int, Int>>()
                val tilesWide = ceil(photoWidth / 256.0).toInt()
                val tilesHigh = ceil(photoHeight / 256.0).toInt()
                val minimumAvailableKiB = coverageMinAvailableMiB * 1024L
                fun availableKiB(resource: JSONObject): Long = Regex("MemAvailable:\\s+(\\d+) kB")
                    .find(resource.getString("meminfo"))!!.groupValues[1].toLong()
                fun awaitCoverageRevision(before: Long): Long {
                    val deadline = SystemClock.uptimeMillis() + 60_000
                    while (native { Native.renderingPending(it) } || state().getJSONObject("document_file").getLong("revision") <= before) {
                        check(host.failure == null) { host.failure!! }
                        check(host.actionError == null) { host.actionError!! }
                        check(SystemClock.uptimeMillis() < deadline) { "Timed out settling coverage stroke" }
                        SystemClock.sleep(20)
                    }
                    return System.nanoTime()
                }
                var stopReason = if (coverageMaxStripes < coverageRows) "configured stripe limit" else "geometric rows complete"
                val beforeCoverage = resources()
                for (row in 0 until min(coverageRows, coverageMaxStripes)) {
                    val beforeResources = resources()
                    if (availableKiB(beforeResources) < minimumAvailableKiB + 512L * 1024) {
                        stopReason = "MemAvailable below guarded pre-stripe headroom"
                        break
                    }
                    val beforeRevision = state().getJSONObject("document_file").getLong("revision")
                    coverageRow = row
                    native { Native.completionTimings(it, true) }
                    val motion = stroke(1000, "coverage")
                    val pendingAtPenUp = native { Native.renderingPending(it) }
                    val settled = awaitCoverageRevision(beforeRevision)
                    val afterResources = resources()
                    val y = photoHeight * (row + .5) / coverageRows
                    val firstTileY = floor((y - size / 2) / 256).toInt().coerceAtLeast(0)
                    val pastTileY = ceil((y + size / 2) / 256).toInt().coerceAtMost(tilesHigh)
                    for (tileY in firstTileY until pastTileY) for (tileX in 0 until tilesWide)
                        geometricTiles.add(tileX to tileY)
                    stripes.put(obj("row" to row, "document_y" to y, "motion" to motion,
                        "pending_at_pen_up" to pendingAtPenUp, "settled_ns" to settled,
                        "completions" to JSONArray(native { Native.completionTimings(it, false) }),
                        "revision_after" to state().getJSONObject("document_file").getLong("revision"),
                        "geometric_support_upper_bound_tiles" to geometricTiles.size, "resources_before" to beforeResources,
                        "resources_after" to afterResources))
                    File(output, "$label-coverage.json").writeText(obj("stripes" to stripes,
                        "stop_reason" to "running", "geometric_support_upper_bound_tiles" to geometricTiles.size,
                        "possible_tile_cells" to tilesWide * tilesHigh).toString())
                    if (availableKiB(afterResources) < minimumAvailableKiB) {
                        stopReason = "MemAvailable below guarded post-stripe headroom"
                        break
                    }
                }
                val afterCoverage = resources()
                val history = JSONObject()
                if (stripes.length() > 0) {
                    history.put("reset_enabled_after_coverage", enabledCommand("liquify_reset"))
                    val beforeUndo = state().getJSONObject("document_file").getLong("revision")
                    history.put("undo_started_ns", System.nanoTime())
                    undoStroke()
                    history.put("undo_settled_ns", awaitCoverageRevision(beforeUndo))
                        .put("reset_enabled_after_undo", enabledCommand("liquify_reset"))
                        .put("after_undo", resources())
                    if (availableKiB(resources()) >= minimumAvailableKiB + 256L * 1024) {
                        native { Native.completionTimings(it, true) }
                        val beforeContinued = state().getJSONObject("document_file").getLong("revision")
                        val continued = stroke(200, "constant")
                        history.put("continued_motion", continued)
                            .put("continued_pending_at_pen_up", native { Native.renderingPending(it) })
                            .put("continued_settled_ns", awaitCoverageRevision(beforeContinued))
                            .put("continued_completions", JSONArray(native { Native.completionTimings(it, false) }))
                            .put("after_continued", resources())
                        val undoAll = JSONArray()
                        repeat(stripes.length()) {
                            val before = state().getJSONObject("document_file").getLong("revision")
                            undoStroke()
                            awaitCoverageRevision(before)
                            undoAll.put(obj("revision" to state().getJSONObject("document_file").getLong("revision"),
                                "reset_enabled" to enabledCommand("liquify_reset"), "resources" to resources()))
                        }
                        history.put("undo_all_steps", undoAll).put("after_undo_all", resources())
                        if (availableKiB(resources()) >= minimumAvailableKiB + 256L * 1024) {
                            val beforeTrim = state().getJSONObject("document_file").getLong("revision")
                            history.put("trim_motion", stroke(200, "constant"))
                                .put("trim_settled_ns", awaitCoverageRevision(beforeTrim))
                                .put("reset_enabled_after_redo_trim", enabledCommand("liquify_reset"))
                                .put("after_redo_trim", resources())
                            SystemClock.sleep(2000)
                            history.put("after_redo_trim_idle", resources())
                        }
                    } else history.put("continued_skipped", "MemAvailable below continued-input headroom")
                }
                File(output, "$label-coverage.json").writeText(obj("stripes" to stripes,
                    "stop_reason" to stopReason, "geometric_support_upper_bound_tiles" to geometricTiles.size,
                    "possible_tile_cells" to tilesWide * tilesHigh,
                    "rows_planned" to coverageRows, "rows_limit" to coverageMaxStripes,
                    "minimum_available_mib" to coverageMinAvailableMiB,
                    "resources_before" to beforeCoverage, "resources_after" to afterCoverage,
                    "history" to history).toString(2))
                result.putString("stream", "\nBRUSH_COMPLETE $label\n")
                finish(Activity.RESULT_OK, result)
                return
            }
            repeat(repeats) { run ->
                if (colorBeforeStrokes) {
                    action(obj("type" to "color", "action" to obj("op" to "quick_color", "white" to (run % 2 == 0))))
                    check(host.snapshot?.optBoolean("brush_ready") == true) { "Changing paint color delayed the prepared brush" }
                }
                if (arguments.getString("navigationBetweenStrokes") == "true") {
                    invoke("zoom_in")
                    SystemClock.sleep(250)
                    invoke("fit_canvas")
                    SystemClock.sleep(arguments.getString("navigationSettleMs", "750")!!.toLong().coerceIn(0, 5000))
                    check(display().getString("present_mode") == "Fifo")
                    check(!display().getBoolean("retained_target"))
                }
                val beforeRevision = state().getJSONObject("document_file").getLong("revision")
                val before = stats()
                val displayBefore = display()
                val cameraBefore = if (mode == "settle") state().getJSONObject("camera") else null
                report(true)
                native { Native.presentationTimings(it, true) }
                native { Native.completionTimings(it, true) }
                val motion = stroke(duration, if (mode == "settle") "constant" else mode)
                if (mode == "settle") {
                    if (settleDelayMs > 0) SystemClock.sleep(settleDelayMs.toLong())
                    val probe = JSONObject()
                    fun timed(name: String, block: () -> Unit) {
                        val start = System.nanoTime()
                        block()
                        probe.put(name, JSONArray(listOf(start, System.nanoTime())))
                    }
                    val properties = Array(2) { i -> MotionEvent.PointerProperties().apply { id = i + 11; toolType = MotionEvent.TOOL_TYPE_FINGER } }
                    val coordinates = Array(2) { MotionEvent.PointerCoords().apply { pressure = 1f; this.size = .1f } }
                    val down = SystemClock.uptimeMillis()
                    fun pinch(action: Int, count: Int, radius: Double) {
                        for (i in 0..1) {
                            coordinates[i].x = (cx + (if (i == 0) -radius else radius)).toFloat() + host.surfaceOrigin.x
                            coordinates[i].y = cy.toFloat() + host.surfaceOrigin.y
                        }
                        val event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, count, properties, coordinates,
                            0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
                        try { check(uiAutomation.injectInputEvent(event, false)) } finally { event.recycle() }
                    }
                    val cameras = JSONArray()
                    val begin = System.nanoTime()
                    probe.put("navigation_begin_ns", begin)
                    probe.put("camera_before", cameraBefore)
                    pinch(MotionEvent.ACTION_DOWN, 1, 160.0)
                    pinch(MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2, 160.0)
                    for (i in 1..120) {
                        val delay = begin + i * 8_333_333L - System.nanoTime()
                        if (delay > 0) LockSupport.parkNanos(delay)
                        pinch(MotionEvent.ACTION_MOVE, 2, 160.0 + 70.0 * sin(i * PI / 120))
                        if (i % 12 == 0) cameras.put(obj("observed_ns" to System.nanoTime(), "camera" to state().getJSONObject("camera")))
                        if (i == 12) probe.put("pending_at_first_navigation_sample", native { Native.renderingPending(it) })
                    }
                    pinch(MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2, 160.0)
                    pinch(MotionEvent.ACTION_UP, 1, 160.0)
                    probe.put("navigation_end_ns", System.nanoTime()).put("cameras", cameras)
                    timed("select_paint") { action(obj("type" to "select_brush", "id" to 1)) }
                    timed("paint_size") { action(obj("type" to "set_brush_size", "value" to 64)) }
                    probe.put("queued_contact", stroke(100, "stationary"))
                    timed("restore_tool") { action(obj("type" to "select_brush", "id" to preset)) }
                    timed("restore_size") { action(obj("type" to "set_brush_size", "value" to size)) }
                    motion.put("settle_probe", probe)
                }
                val displayAfterInput = display()
                if (mode !in listOf("settle", "object-affine")) {
                    val ink = displayAfterInput.getString("ink_present_mode")
                    check(displayAfterInput.getString("present_mode") == ink)
                    check(displayAfterInput.getBoolean("retained_target") == (ink == "SharedDemandRefresh"))
                }
                waitFor { !native { Native.renderingPending(it) } }
                val settled = System.nanoTime()
                SystemClock.sleep(1000)
                val data = report(false)
                val present = native { JSONArray(Native.presentationTimings(it, false)) }
                val completions = native { JSONArray(Native.completionTimings(it, false)) }
                check(completions.length() < 32768) { "Completion observation capacity exceeded" }
                waitFor { state().getJSONObject("document_file").getLong("revision") > beforeRevision }
                val after = state()
                check(host.failure == null) { host.failure!! }
                check(host.actionError == null) { host.actionError!! }
                check(data.getJSONArray("frames").length() > 0)
                data.put("motion", motion).put("presentation", present).put("renderer_before", before)
                    .put("settled_ns", settled)
                    .put("completions", completions)
                    .put("renderer_after", stats()).put("display_before", displayBefore)
                    .put("display_after_input", displayAfterInput).put("display_after_drain", display())
                    .put("state_after", after).put("resources_after", resources())
                File(output, "$label-$run.json").writeText(data.toString())
                if (run == 0) uiAutomation.takeScreenshot()?.let { bitmap ->
                    File(output, "$label.png").outputStream().use { bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
                    bitmap.recycle()
                }
                if (run == 0 && mode == "visual") {
                    val zoom = state().getJSONObject("camera").getDouble("zoom")
                    runOnMainSync { host.scroll(cx.toFloat(), (cy - 140).toFloat(), 0f,
                        (ln(zoom) / .0015 / 40).toFloat(), true, false) }
                    native { Unit }
                    SystemClock.sleep(1500)
                    check(abs(state().getJSONObject("camera").getDouble("zoom") - 1.0) < .001)
                    uiAutomation.takeScreenshot()?.let { bitmap ->
                        File(output, "$label-detail.png").outputStream().use { bitmap.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it) }
                        bitmap.recycle()
                    }
                    invoke("fit_canvas")
                }
                sendStatus(0, Bundle().apply { putString("stream", "BRUSH_RUN $label $run\n") })
                if (run == repeats - 1 && memoryIdleMs > 0) {
                    File(output, "$label-idle-before.json").writeText(resources().toString())
                    SystemClock.sleep(memoryIdleMs)
                    File(output, "$label-idle-after.json").writeText(resources().toString())
                }
                if (mode in listOf("lifts", "pauses")) repeat(duration / (if (mode == "pauses") contactCycle * 5 else 200)) { undoStroke() } else repeat(if (mode == "settle") 2 else 1) { undoStroke() }
                if (mode == "settle") invoke("fit_canvas")
                SystemClock.sleep(2000)
            }
            result.putString("stream", "\nBRUSH_COMPLETE $label\n")
        } catch (error: Throwable) {
            output?.let { File(it, "$label-error.txt").writeText(error.stackTraceToString()) }
            runCatching { captureFailure?.invoke() }.onFailure { captureError ->
                output?.let { File(it, "$label-error.txt").appendText("\n${captureError.stackTraceToString()}") }
            }
            result.putString("stream", "\n${error.stackTraceToString()}\n")
            finish(Activity.RESULT_CANCELED, result)
            return
        } finally {
            samplingMemory.set(false)
            memorySampler?.interrupt()
            memorySampler?.join(1000)
            activity?.let { runOnMainSync { it.finish() } }
            AppStorage.directoryForTest = null
            DocumentController.nativeFileJobsForTest = false
        }
        finish(Activity.RESULT_OK, result)
    }
}

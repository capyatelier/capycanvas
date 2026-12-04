package art.capycanvas

import android.graphics.Bitmap
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.junit4.ComposeTestRule
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.rules.ExternalResource
import java.io.File
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

internal val instrumentation get() = InstrumentationRegistry.getInstrumentation()

internal fun startupTheme(): String {
    val theme = InstrumentationRegistry.getArguments().getString("theme") ?: "dark"
    require(theme in listOf("light", "dark"))
    instrumentation.targetContext.getSharedPreferences(CanvasHost.preferencesName, 0).edit()
        .putString("settings", obj("version" to 1, "theme" to theme, "language" to "en").toString()).commit()
    return theme
}

internal fun homeScreenShows(icon: String) = instrumentation.targetContext.let { context ->
    context.packageManager.queryIntentActivities(android.content.Intent(android.content.Intent.ACTION_MAIN)
        .addCategory(android.content.Intent.CATEGORY_LAUNCHER).setPackage(context.packageName), 0)
        .map { it.activityInfo.name } == listOf(HomeScreenIcon.launcher(context, icon).className)
}

fun jsonValue(value: Any?): Any? = when (value) {
    is JSONObject -> value.keys().asSequence().associateWith { jsonValue(value.get(it)) }
    is JSONArray -> (0 until value.length()).map { jsonValue(value.get(it)) }
    is Number -> value.toString().toBigDecimal().stripTrailingZeros()
    JSONObject.NULL -> null
    else -> value
}

class CapyDeviceRule(private val nativeFileJobs: Boolean = false) : ExternalResource() {
    lateinit var root: File
        private set
    val recovery get() = AppStorage.of(instrumentation.targetContext).sessions
    private lateinit var userPreferences: Map<String, *>
    fun landscape(scenario: ActivityScenario<MainActivity>) = orient(scenario, true)
    fun portrait(scenario: ActivityScenario<MainActivity>) = orient(scenario, false)
    private fun orient(scenario: ActivityScenario<MainActivity>, landscape: Boolean) {
        fun turned(activity: MainActivity) = (activity.resources.configuration.orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE) != landscape
        var turn = false
        scenario.onActivity {
            it.requestedOrientation = if (landscape) android.content.pm.ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE else android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            turn = turned(it)
        }
        val until = SystemClock.uptimeMillis() + 10_000
        while (turn && SystemClock.uptimeMillis() < until) {
            SystemClock.sleep(50)
            scenario.onActivity { turn = turned(it) }
        }
        assertFalse("The fixture uses the ${if (landscape) "landscape" else "portrait"} tablet layout", turn)
    }
    override fun before() {
        val context = instrumentation.targetContext
        userPreferences = context.getSharedPreferences("capy-canvas", 0).all
        val fixture = InstrumentationRegistry.getArguments().getString("restartFixture")
        require(fixture == null || fixture.matches(Regex("[a-zA-Z0-9_-]{1,64}")))
        root = File(context.cacheDir, if(fixture == null)"capy-tests/${UUID.randomUUID()}" else "capy-tests/restart-$fixture").apply {mkdirs()}
        AppStorage.directoryForTest = root
        DocumentController.nativeFileJobsForTest = nativeFileJobs
    }
    override fun after() {
        val context = instrumentation.targetContext
        context.deleteSharedPreferences(CanvasHost.preferencesName)
        AppStorage.directoryForTest = null
        DocumentController.nativeFileJobsForTest = false
        if(InstrumentationRegistry.getArguments().getString("restartPhase") != "prepare")root.deleteRecursively()
        assertEquals("User preferences are preserved", userPreferences, context.getSharedPreferences("capy-canvas", 0).all)
    }
}

fun ActivityScenario<MainActivity>.activity(): MainActivity {
    var result: MainActivity? = null
    onActivity { result = it }
    return result!!
}

/** Pass the test's [compose] rule, if it has one: that rule owns the frame clock
 * the launching window needs to compose its canvas. */
fun launchCapy(timeout: Long = 60_000, compose: ComposeTestRule? = null): ActivityScenario<MainActivity> =
    ActivityScenario.launch(MainActivity::class.java).also { it.activity().host.awaitReady(timeout, compose) }

fun CanvasHost.awaitReady(timeout: Long = 60_000, compose: ComposeTestRule? = null) =
    awaitMain("brush and workspace ready", timeout, { "brush=${snapshot?.optBoolean("brush_ready")}, recovery=${recovery.ready}, workspace=$workspaceManager" }, compose) {
        snapshot?.optBoolean("brush_ready") == true && recovery.ready && workspaceManager?.let { it.optBoolean("ready") && !it.optBoolean("busy") } == true
    }

fun CanvasHost.narrowPhotoPanels(compose: ComposeTestRule) {
    awaitMain("workspace available before narrow brush preparation", 30_000, { "$workspaceManager" }, compose) {
        snapshot != null && workspaceManager?.optBoolean("ready") == true && workspaceManager?.optBoolean("busy") == false
    }
    instrumentation.runOnMainSync { workspaceInput(obj("type" to "switch", "id" to "builtin:workspace:photographer")) }
    awaitMain("Photo workspace", 30_000, { "$workspaceManager" }, compose) {
        workspaceManager?.optString("id") == "builtin:workspace:photographer" && workspaceManager?.optBoolean("busy") == false
    }
    instrumentation.runOnMainSync {
        for (panel in listOf("tools", "brushes", "color", "palettes", "sizes", "layers", "navigator", "proof")) customize(obj("type" to "set_panel_visible", "panel" to panel, "visible" to false))
        for (panel in listOf("properties", "tool_settings")) customize(obj("type" to "set_panel_visible", "panel" to panel, "visible" to true))
    }
}

fun CanvasHost.awaitMain(label: String, timeout: Long = 10_000, diagnostics: () -> String = { "" }, condition: () -> Boolean) =
    awaitMain(label, timeout, diagnostics, null, condition)

/** Polls [condition] on the main thread, advancing [compose]'s clock between polls. */
fun CanvasHost.awaitMain(label: String, timeout: Long, diagnostics: () -> String, compose: ComposeTestRule?, condition: () -> Boolean) {
    val until = SystemClock.uptimeMillis() + timeout
    do {
        var ready = false
        instrumentation.runOnMainSync { assertNull(failure); assertNull(actionError); ready = condition() }
        if (ready) return
        compose?.mainClock?.takeIf { it.autoAdvance }?.advanceTimeByFrame()
        SystemClock.sleep(16)
    } while (SystemClock.uptimeMillis() < until)
    fail("Timed out: $label" + diagnostics().let { if (it.isEmpty()) "" else "; $it" })
}

fun CanvasHost.drain(action: JSONObject? = null, seconds: Long = 15) {
    val done = CountDownLatch(1)
    instrumentation.runOnMainSync { action?.let { dispatch(it) }; query(obj("type" to "catalog")) { done.countDown() } }
    assertTrue("Native UI publication", done.await(seconds, TimeUnit.SECONDS))
}

fun CanvasHost.panelGroup(panel: String): JSONObject {
    fun find(node: JSONObject): JSONObject? = when (node.getString("kind")) {
        "tabs" -> node.takeIf { panel in it.array("panels").values() }
        "split" -> find(node.getJSONObject("first")) ?: find(node.getJSONObject("second"))
        else -> null
    }
    val layout = snapshot!!.getJSONObject("state").getJSONObject("workspace").getJSONObject("layout")
    return (layout.array("bands").objects() + layout.array("floating").objects())
        .firstNotNullOfOrNull { find(it.getJSONObject("root")) } ?: error("No $panel panel in the workspace")
}

fun CanvasHost.workspaceCapture(): String {
    var result = ""
    val done = CountDownLatch(1)
    instrumentation.runOnMainSync {
        CoroutineScope(Dispatchers.Main).launch {
            result = withNative { Native.workspace(it, obj("type" to "capture").toString()) }; done.countDown()
        }
    }
    assertTrue(done.await(10, TimeUnit.SECONDS))
    val capture = JSONObject(result)
    return capture.put("history", capture.getJSONObject("history").getJSONObject("head")).toString()
}

fun CanvasHost.measurementReport(reset: Boolean = false): JSONObject {
    val done = CountDownLatch(1)
    var report = JSONObject()
    measurements(reset) { report = it; done.countDown() }
    assertTrue("Measurement report", done.await(30, TimeUnit.SECONDS))
    return report
}

fun documentRequest(handle: Long, command: String): Pair<Int, JSONObject> {
    Native.dispatch(handle, obj("type" to "invoke", "command" to command).toString())
    fun state() = JSONObject(Native.snapshot(handle)!!).getJSONObject("state")
    fun request(state: JSONObject) = state.array("requests").objects().first { it.getJSONObject("kind").optString("type") == "document" }
    var state = state()
    if (request(state).getJSONObject("kind").getJSONObject("request").getString("type") == "confirm_close") {
        Native.documentClose(handle, request(state).getInt("id"), "\"discard\"")
        state = state()
    }
    return request(state).getInt("id") to state.getJSONObject("document_file")
}

/** Chooses a [width] × [height] px sheet of white paper in the pending New request's dialog, then creates it. */
fun orderDrawing(handle: Long, width: Int, height: Int, space: String = "Srgb", depth: String = "U8", create: Boolean = true, paper: String? = null) {
    fun act(op: String, vararg fields: Pair<String, Any?>) = Native.dispatch(handle, obj("type" to "new_drawing", "action" to obj("op" to op, *fields)).toString())
    act("open", "screen" to null, "untitled" to 1)
    act("unit", "unit" to "px")
    act("resolution", "value" to 300)
    act("width", "value" to width)
    act("height", "value" to height)
    act("space", "space" to space)
    act("depth", "depth" to depth)
    act("blending", "blending" to "Perceptual")
    act("paper")
    if (paper != null) act("pick_paper", "id" to paper)
    act("paper_relief", "value" to 0)
    act("use_paper")
    act("paper_color")
    act("paper_color_value", "color" to obj("space" to "Srgb", "rgba" to JSONArray(listOf(1, 1, 1, 1))))
    act("use_paper_color")
    if (create) act("create")
}

/** Creates a [width] × [height] px drawing through the project worker while the host's own document jobs stand aside. */
fun CanvasHost.createDrawing(width: Int, height: Int, space: String = "Srgb", depth: String = "U8", paper: String? = null) {
    val hostFileJobs = DocumentController.nativeFileJobsForTest
    DocumentController.nativeFileJobsForTest = true
    try {
        val task = runBlocking { withNative { h ->
            val (id, file) = documentRequest(h, "new_document")
            orderDrawing(h, width, height, space, depth, paper = paper)
            Native.projectTask(h, id, "null", file.getLong("epoch"), file.getLong("revision"))
        } }
        try {
            Native.projectWork(task, -1, "")
            val until = SystemClock.uptimeMillis() + 60_000
            while (true) {
                try { runBlocking { withNative { Native.projectAdopt(it, task, "null") } }; break }
                catch (e: IllegalStateException) { if (e.message?.contains("Wait for drawing capture") != true || SystemClock.uptimeMillis() > until) throw e }
                documentChanged(); SystemClock.sleep(16)
            }
        } finally { Native.projectFree(task) }
        documentChanged()
        awaitMain("the New request completes", 30_000) {
            snapshot?.objectOrNull("state")?.array("requests")?.objects()?.none { it.getJSONObject("kind").optString("type") == "document" } == true
        }
    } finally { DocumentController.nativeFileJobsForTest = hostFileJobs }
}

fun CanvasHost.newDocument(width: Int, height: Int) {
    createDrawing(width, height)
    awaitMain("the new ${width}x$height drawing", 120_000) {
        snapshot?.optJSONObject("state")?.array("tabs")?.optJSONObject(0)?.optInt("width") == width && snapshot?.optBoolean("brush_ready") == true
    }
}

fun CanvasHost.openDocument(file: File) {
    val hostFileJobs = DocumentController.nativeFileJobsForTest
    DocumentController.nativeFileJobsForTest = true
    try {
        val task = runBlocking { withNative { handle ->
            val (id, document) = documentRequest(handle, "open_document")
            Native.projectTask(handle, id, "null", document.getLong("epoch"), document.getLong("revision"))
        } }
        val epoch = try {
            Native.projectWork(task, ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).detachFd(), "")
            runBlocking { withNative { handle ->
                Native.projectAdopt(handle, task, "null")
                val now = System.nanoTime(); Native.frame(handle, now, now + 16_666_667)
                Native.dispatch(handle, obj("type" to "close_settings").toString())
                JSONObject(Native.snapshot(handle)!!).getJSONObject("state").getJSONObject("document_file").getLong("epoch")
            } }
        } finally { Native.projectFree(task) }
        instrumentation.runOnMainSync { documentChanged() }
        awaitMain("the opened drawing", 120_000) {
            snapshot?.optBoolean("shaders_ready") == true &&
                snapshot?.optJSONObject("state")?.optJSONObject("document_file")?.optLong("epoch") == epoch
        }
    } finally { DocumentController.nativeFileJobsForTest = hostFileJobs }
}

fun CanvasHost.importImage(file: File) {
    val hostFileJobs = DocumentController.nativeFileJobsForTest
    DocumentController.nativeFileJobsForTest = true
    try {
        val control = Native.captureControl()
        val task = runBlocking { withNative { h ->
            Native.dispatch(h, obj("type" to "invoke", "command" to "import_image").toString())
            val request = JSONArray(Native.query(h, obj("type" to "requests").toString())).objects().first { it.getJSONObject("kind").optString("type") == "document" }
            Native.imageImportTask(h, request.getInt("id"), Native.imageImportContext(h, "null", "null"), control)
        } }
        try {
            Native.imageImportRead(task, ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).detachFd(), file.name)
            Native.imageImportPrepare(task)
            runBlocking { withNative { Native.imageImportAdopt(it, task) } }
        } finally { Native.imageImportFree(task); Native.captureFree(control) }
        instrumentation.runOnMainSync { documentChanged() }
        awaitMain("the imported layer's request completes") {
            snapshot?.optJSONObject("state")?.array("requests")?.objects()?.none { it.getJSONObject("kind").optString("type") == "document" } == true
        }
    } finally { DocumentController.nativeFileJobsForTest = hostFileJobs }
}

fun CanvasHost.importStripes(width: Int, height: Int) {
    val stripes = File(instrumentation.targetContext.cacheDir, "Stripes.png")
    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
    try {
        val canvas = android.graphics.Canvas(bitmap)
        canvas.drawColor(android.graphics.Color.BLACK)
        val white = android.graphics.Paint().apply { color = android.graphics.Color.WHITE }
        for (x in 0 until width step 16) canvas.drawRect(x.toFloat(), 0f, x + 8f, height.toFloat(), white)
        stripes.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    } finally { bitmap.recycle() }
    importImage(stripes)
}

fun awaitCanvasPresentation(host: CanvasHost) {
    val deadline = SystemClock.uptimeMillis() + 30_000
    var presented = false
    do {
        presented = runBlocking { host.withNative {
            val display = JSONObject(Native.displayStatus(it))
            !Native.renderingPending(it) && display.optLong("completed_frames") == display.optLong("submitted_frames") &&
            !display.isNull("presented_canvas_revision") &&
                display.getLong("canvas_revision") == display.getLong("presented_canvas_revision")
        } }
        if (!presented) SystemClock.sleep(16)
    } while (!presented && SystemClock.uptimeMillis() < deadline)
    assertTrue("Current document composition is presented", presented)
}

private fun awaitNativeCaptureFrame(owner: () -> View) {
    android.app.UiAutomation::class.java.getMethod("syncInputTransactions").invoke(instrumentation.uiAutomation)
    val view = owner()
    val committed = CountDownLatch(1)
    instrumentation.runOnMainSync {
        assertTrue("The private root owns its capture", view.isAttachedToWindow && view.hasWindowFocus())
        assertEquals(instrumentation.targetContext.packageName, view.context.packageName)
        view.viewTreeObserver.registerFrameCommitCallback { committed.countDown() }
        view.invalidate()
    }
    assertTrue("The focused native capture frame commits", committed.await(5, TimeUnit.SECONDS))
}

internal fun awaitNativeCaptureFrame(owner: View) = awaitNativeCaptureFrame { owner }

internal fun awaitNativeCaptureFrame(activity: MainActivity, compose: ComposeTestRule? = null) = awaitNativeCaptureFrame {
    val decor = activity.window.decorView
    var owner: View? = null
    activity.host.awaitMain("Capture uses the native viewport", 10_000, { "" }, compose) {
        val viewport = activity.host.snapshot!!.getJSONObject("layout").getJSONArray("viewport")
        val density = activity.resources.displayMetrics.density
        owner = WindowInspector.getGlobalWindowViews().lastOrNull {
            it.isAttachedToWindow && it.hasWindowFocus() && it.context.packageName == instrumentation.targetContext.packageName
        }
        (activity.resources.configuration.orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE) == (decor.width > decor.height) &&
            kotlin.math.abs(viewport.getDouble(0) - decor.width / density) < .01 &&
            kotlin.math.abs(viewport.getDouble(1) - decor.height / density) < .01 && owner != null
    }
    checkNotNull(owner)
}

fun screenshot(path: String, inspect: ((Bitmap) -> Unit)? = null) {
    val file = File(instrumentation.targetContext.getExternalFilesDir(null), path).apply { parentFile!!.mkdirs() }
    val bitmap = instrumentation.uiAutomation.takeScreenshot() ?: return
    try {
        file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        inspect?.let { check -> bitmap.copy(Bitmap.Config.ARGB_8888, false).let { pixels -> try { check(pixels) } finally { pixels.recycle() } } }
    } finally { bitmap.recycle() }
}

fun shell(command: String) {
    ParcelFileDescriptor.AutoCloseInputStream(instrumentation.uiAutomation.executeShellCommand(command)).use { it.readBytes() }
}

fun wakeDevice() {
    shell("input keyevent KEYCODE_WAKEUP")
    shell("wm dismiss-keyguard")
}

fun pressKey(code: Int, meta: Int = 0) {
    val now = SystemClock.uptimeMillis()
    for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP))
        instrumentation.sendKeySync(KeyEvent(now, now, action, code, 0, meta, -1, 0, 0, InputDevice.SOURCE_KEYBOARD))
}

fun toolSource(tool: Int) = when (tool) {
    MotionEvent.TOOL_TYPE_STYLUS -> InputDevice.SOURCE_STYLUS
    MotionEvent.TOOL_TYPE_MOUSE -> InputDevice.SOURCE_MOUSE
    else -> InputDevice.SOURCE_TOUCHSCREEN
}

fun motion(tool: Int, action: Int, point: Offset, downAt: Long, button: Int = MotionEvent.BUTTON_PRIMARY, meta: Int = 0): MotionEvent {
    val buttons = if (tool == MotionEvent.TOOL_TYPE_MOUSE && action != MotionEvent.ACTION_UP && action != MotionEvent.ACTION_CANCEL) button else 0
    return MotionEvent.obtain(downAt, SystemClock.uptimeMillis(), action, 1,
        arrayOf(MotionEvent.PointerProperties().apply { id = 0; toolType = tool }),
        arrayOf(MotionEvent.PointerCoords().apply { x = point.x; y = point.y; pressure = if (action == MotionEvent.ACTION_UP) 0f else .7f }),
        meta, buttons, 1f, 1f, 0, 0, toolSource(tool), 0)
}

fun tabs(id: Int, vararg panels: String, style: String = "icon") = obj("kind" to "tabs", "id" to id,
    "panels" to JSONArray(panels.toList()), "active" to panels[0], "tab_style" to style)

inline fun <reified T> View.descendant(): T? {
    val pending = ArrayDeque(listOf(this))
    while (pending.isNotEmpty()) {
        val next = pending.removeFirst()
        if (next is T) return next
        if (next is ViewGroup) for (i in 0 until next.childCount) pending.add(next.getChildAt(i))
    }
    return null
}

fun semanticsRoots(): List<ViewRootForTest> = WindowInspector.getGlobalWindowViews().mapNotNull { it.descendant<ViewRootForTest>() }

fun SemanticsNode.find(match: (SemanticsNode) -> Boolean): SemanticsNode? =
    if (match(this)) this else children.firstNotNullOfOrNull { it.find(match) }

fun ViewRootForTest.find(match: (SemanticsNode) -> Boolean) = semanticsOwner.unmergedRootSemanticsNode.find(match)

fun hasTag(tag: String): (SemanticsNode) -> Boolean = { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

fun hasLabel(text: String): (SemanticsNode) -> Boolean = { node -> node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true }

fun findNode(match: (SemanticsNode) -> Boolean, first: ViewRootForTest? = null): Pair<ViewRootForTest, SemanticsNode>? =
    (listOfNotNull(first) + semanticsRoots().filter { it !== first }).firstNotNullOfOrNull { root -> root.find(match)?.let { root to it } }

fun findTag(tag: String, first: ViewRootForTest? = null) = findNode(hasTag(tag), first)

internal fun assertBrushSizeLabelsAtFontScales(activity: MainActivity, host: CanvasHost, compose: ComposeTestRule? = null) {
    val original = android.content.res.Configuration(activity.resources.configuration)
    val labels = host.catalog.array("brush_sizes").objects().map { it.getString("label") }
    fun text(tile: SemanticsNode) = checkNotNull(tile.find { it.config.getOrNull(SemanticsActions.GetTextLayoutResult) != null })
    fun layout(node: SemanticsNode): androidx.compose.ui.text.TextLayoutResult {
        val result = mutableListOf<androidx.compose.ui.text.TextLayoutResult>()
        assertTrue(node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(result))
        return result.single()
    }
    fun configuration(value: android.content.res.Configuration) {
        instrumentation.runOnMainSync {
            @Suppress("DEPRECATION")
            activity.resources.updateConfiguration(value, activity.resources.displayMetrics)
            activity.window.decorView.dispatchConfigurationChanged(value)
            activity.onConfigurationChanged(value)
        }
        host.awaitMain("Sizes labels use font scale ${value.fontScale}", 10_000, { "font=${activity.resources.configuration.fontScale}" }, compose) {
            findTag("size-preset-${labels.first()}")?.second?.let { layout(text(it)).layoutInput.density.fontScale == value.fontScale } == true
        }
    }
    try {
        for (scale in listOf(original.fontScale, 1.1f, 2f).distinct()) {
            configuration(android.content.res.Configuration(original).apply { fontScale = scale })
            instrumentation.runOnMainSync {
                var width: Float? = null
                for (label in labels) {
                    val tile = checkNotNull(findTag("size-preset-$label")).second
                    val node = text(tile)
                    val measured = layout(node)
                    val density = measured.layoutInput.density.density
                    val message = "$label at font scale $scale; text=${measured.size}, tile=${tile.size}, density=$density"
                    assertEquals("$message uses the requested font scale", scale, measured.layoutInput.density.fontScale, 0f)
                    assertEquals("$message uses one line", 1, measured.lineCount)
                    assertFalse("$message shows the complete label height", measured.didOverflowHeight)
                    assertFalse("$message never ellipsizes", measured.isLineEllipsized(0))
                    assertEquals("$message measures the preset label", label, measured.layoutInput.text.text)
                    assertEquals("$message retains every digit", label.length, measured.getLineEnd(0, visibleEnd = true))
                    val t = tile.positionInRoot
                    val p = node.positionInRoot
                    assertTrue("$message starts below the dot row", p.y >= t.y + 24f * density - .5f)
                    if (scale == 1f) assertEquals("$message keeps the normal tile height", 44f * density, tile.size.height.toFloat(), 1f)
                    assertTrue("$message shows the complete line", p.x + measured.getLineLeft(0) >= t.x - .5f &&
                        p.y + measured.getLineTop(0) >= t.y - .5f && p.x + measured.getLineRight(0) <= t.x + tile.size.width + .5f &&
                        p.y + measured.getLineBottom(0) <= t.y + tile.size.height + .5f)
                    assertTrue("$message stays inside its tile", p.x >= t.x - 1 && p.y >= t.y - 1 &&
                        p.x + node.size.width <= t.x + tile.size.width + 1 && p.y + node.size.height <= t.y + tile.size.height + 1)
                    width?.let { assertEquals("$message has the uniform tile width", it, tile.size.width.toFloat(), 1f) }
                    width = tile.size.width.toFloat()
                }
            }
        }
    } finally {
        configuration(original)
    }
}

internal fun createEnglishHostForTest(profiling: Boolean = false): Long = Native.create("", arrayOf("en"), "", profiling)

internal fun CanvasHost.writeDrawingCopy(file: File, compose: ComposeTestRule? = null) = runBlocking {
    val previous = DocumentController.nativeFileJobsForTest
    DocumentController.nativeFileJobsForTest = true
    var task = 0L; var request = 0
    try {
        withNative { Native.dispatch(it,obj("type" to "invoke","command" to "save_document_as").toString()) }
        documentChanged()
        awaitMain("Save As requests a document", 30_000) {
            snapshot?.objectOrNull("state")?.array("requests")?.objects()?.any { it.getJSONObject("kind").optString("type") == "document" } == true
        }
        val state = checkNotNull(snapshot).getJSONObject("state")
        withNative { handle ->
            request = state.array("requests").objects().first {it.getJSONObject("kind").optString("type") == "document"}.getInt("id")
            val owner = state.getJSONObject("document_file")
            task = Native.projectTask(handle,request,obj("uri" to android.net.Uri.fromFile(file).toString(),"name" to file.name).toString(),owner.getLong("epoch"),owner.getLong("revision"))
        }
        kotlinx.coroutines.withContext(Dispatchers.IO) {
            Native.projectWork(task,ParcelFileDescriptor.open(file,ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE or ParcelFileDescriptor.MODE_READ_WRITE).detachFd(),"")
        }
    } finally {
        try {
            if(request != 0)withNative {Native.documentComplete(it,request,false,"null")}
            kotlinx.coroutines.withContext(Dispatchers.IO) {if(task != 0L)Native.projectFree(task)}
            documentChanged(); drain()
            compose?.waitForIdle() ?: instrumentation.waitForIdleSync()
        } finally { DocumentController.nativeFileJobsForTest = previous }
    }
}

fun tapOutsideDialog(activity: MainActivity, tag: String) {
    var point = Offset.Zero
    instrumentation.runOnMainSync {
        val root = checkNotNull(findTag(tag)).first.view
        val origin = IntArray(2);root.getLocationOnScreen(origin)
        val dialog = androidx.compose.ui.geometry.Rect(origin[0].toFloat(),origin[1].toFloat(),origin[0]+root.width.toFloat(),origin[1]+root.height.toFloat())
        val app = activity.window.decorView
        val window = IntArray(2);app.getLocationOnScreen(window)
        point = Offset(window[0]+2f,window[1]+app.height/2f)
        assertFalse("The dismissal contact is outside native dialog content: $point in $dialog",dialog.contains(point))
    }
    val started = SystemClock.uptimeMillis()
    for (phase in listOf(MotionEvent.ACTION_DOWN,MotionEvent.ACTION_UP)) {
        val event = motion(MotionEvent.TOOL_TYPE_FINGER,phase,point,started)
        try { assertTrue(instrumentation.uiAutomation.injectInputEvent(event,true)) } finally { event.recycle() }
    }
}

fun assertAlertResponseOrder(host: CanvasHost, primaryTag: String) {
    host.awaitMain("Alert responses are composed") { findTag(primaryTag) != null }
    val (owner,_) = checkNotNull(findTag(primaryTag))
    val parent = checkNotNull(findTag("workspace")).first.view
    val original = parent.layoutDirection
    fun bounds(primary: Boolean) = if(primary)checkNotNull(findTag(primaryTag)).second.boundsInRoot
        else checkNotNull(findNode(hasLabel(host.bootstrap!!.getJSONObject("common").getString("cancel")),owner)).second.boundsInRoot
    try {
        for (direction in listOf(View.LAYOUT_DIRECTION_LTR,View.LAYOUT_DIRECTION_RTL)) {
            instrumentation.runOnMainSync { parent.layoutDirection = direction }
            host.awaitMain("Alert responses follow native direction $direction",diagnostics = {
                "native=${parent.layoutDirection}; compose=${findTag(primaryTag)?.second?.layoutInfo?.layoutDirection}; cancel=${bounds(false)}; primary=${bounds(true)}"
            }) {
                val cancel = bounds(false);val primary = bounds(true)
                val rtl = checkNotNull(findTag(primaryTag)).second.layoutInfo.layoutDirection == androidx.compose.ui.unit.LayoutDirection.Rtl
                rtl == (direction == View.LAYOUT_DIRECTION_RTL) && if(primary.top>=cancel.bottom)true
                else cancel.top<primary.bottom && primary.top<cancel.bottom &&
                    if(direction == View.LAYOUT_DIRECTION_RTL)primary.center.x<cancel.center.x else primary.center.x>cancel.center.x
            }
        }
    } finally { instrumentation.runOnMainSync { parent.layoutDirection = original } }
}

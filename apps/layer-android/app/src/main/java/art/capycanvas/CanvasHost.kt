package art.capycanvas

import android.app.Application
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.util.Log
import android.view.Choreographer
import android.view.KeyCharacterMap
import android.view.MotionEvent
import android.view.Surface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.roundToInt

internal data class CameraReadout(val zoomPercent: Int, val rotationDegrees: Int)

internal fun obj(vararg pairs: Pair<String, Any?>) = JSONObject().apply {
    pairs.forEach { (key, value) -> put(key, value ?: JSONObject.NULL) }
}
internal fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }
internal fun JSONArray.values(): List<Any> = (0 until length()).map { get(it) }
internal fun JSONObject.array(key: String) = optJSONArray(key) ?: JSONArray()
internal fun JSONObject.objectOrNull(key: String) = optJSONObject(key)
internal fun JSONObject.nullableString(key: String) = if (isNull(key)) null else optString(key)
internal fun JSONObject.number(key: String, default: Double = 0.0) = optDouble(key, default).toFloat()
internal fun JSONObject.copy() = JSONObject().also { copy -> keys().forEach { copy.put(it, opt(it)) } }

/** Platform ownership and transport, not application policy. The UI never waits
 * for a GPU submission. One dedicated Looper owns both Rust and the swapchain. */
class CanvasHost @JvmOverloads constructor(application: Application, screen: JSONObject? = null) : AndroidViewModel(application) {
    internal val layerSwipe=LayerSwipe()
    internal val palettes=PaletteController(this)
    internal var workspaceInteraction: DockInteraction? = null
    internal val workspaceFocus = androidx.compose.ui.focus.FocusRequester()
    internal var workspaceOpener: androidx.compose.ui.focus.FocusRequester? = null
    internal var phoneContactEpoch by androidx.compose.runtime.mutableIntStateOf(0)
        private set
    internal fun retirePhoneContacts() {
        workspaceInteraction?.takeIf { it.phone != null }?.let { it.retireContextRequest(); it.phone?.retire() }
        phoneContactEpoch++
    }
    internal var windowInsets: android.view.WindowInsets? = null
    internal var windowMetricsChanged: (() -> Unit)? = null
    internal fun deviceClass(phone: Boolean) = post { Native.deviceClass(handle, phone); publish(true); wake() }
    internal val textCursorRegions = mutableMapOf<Any, TextCursorRegion>()
    internal val proof=ProofController(this)
    internal val hdr=HdrController(this)
    companion object {
        /** Instrumentation can hold device creation while checking the real UI. */
        @Volatile internal var beforeGpuAttachForTest: (() -> Unit)? = null
        internal val preferencesName get() = AppStorage.directoryForTest?.let { "capy-test-${it.hashCode()}" } ?: "capy-canvas"
    }
    internal val strokeRecording = StrokeRecording(this)
    internal var calibrationPenBounds: androidx.compose.ui.geometry.Rect? = null
    internal var brushSettingsBounds: androidx.compose.ui.geometry.Rect? = null
    internal var brushSettingsKeyHandler: ((android.view.KeyEvent) -> Boolean)? = null
    internal var brushSettingsFocused = false
    internal val brushSwatches = androidx.collection.LruCache<Int, Pair<Long, androidx.compose.ui.graphics.ImageBitmap>>(64)
    internal val tipPreviews = androidx.collection.LruCache<String, ByteArray>(64)
    internal val texturePreviews = androidx.collection.LruCache<String, ByteArray>(64)
    private var calibrationPenContact: Long? = null
    private val calibrationContacts = mutableSetOf<Long>()
    private var calibrationPenHover = false
    internal var calibrationMotionActive by mutableStateOf(false)
        private set
    internal fun endCalibrationMotion() {
        calibrationContacts.clear(); calibrationPenHover = false; calibrationPenContact = null; calibrationMotionActive = false
    }
    private fun calibrationMotion(event: MotionEvent) {
        val bounds = calibrationPenBounds ?: return endCalibrationMotion()
        val index = event.actionIndex
        val inside = bounds.contains(androidx.compose.ui.geometry.Offset(event.getX(index), event.getY(index)))
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (inside) calibrationContacts.add(pointerContactId(event, index))
                calibrationPenHover = false
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> { calibrationContacts.remove(pointerContactId(event, index)); calibrationPenHover = false }
            MotionEvent.ACTION_CANCEL -> { calibrationContacts.clear(); calibrationPenHover = false }
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> calibrationPenHover = inside &&
                (event.getToolType(index) == MotionEvent.TOOL_TYPE_STYLUS || event.getToolType(index) == MotionEvent.TOOL_TYPE_ERASER)
            MotionEvent.ACTION_HOVER_EXIT -> calibrationPenHover = false
        }
        calibrationMotionActive = calibrationContacts.isNotEmpty() || calibrationPenHover
    }
    private var lastPenDevice: JSONObject? = null
    private var lastPenRotation = -1
    private var lastPenDocument = 0L
    private var lastPenEpoch = -1L
    internal fun forgetPenDevice(id: Int) {
        if (lastPenDevice?.getLong("id")?.ushr(16)?.toInt() == id) lastPenDevice = null
    }
    internal fun registerPen(event: MotionEvent, index: Int, rotation: Int): JSONObject {
        val id = pointerContactId(event, index)
        val document = drawingTabs.selected
        val epoch = snapshot?.optJSONObject("state")?.optJSONObject("document_file")?.optLong("epoch") ?: 0L
        val previous = lastPenDevice
        if (previous != null && previous.getLong("id") == id && lastPenRotation == rotation &&
            lastPenDocument == document && lastPenEpoch == epoch) return previous
        val device = event.device
        val key = device?.descriptor?.takeIf { it.isNotEmpty() }?.let { "android:$it" } ?: "android:pen"
        val label = device?.name.orEmpty()
        val info = obj("id" to id, "key" to key, "label" to label, "native_to_surface" to androidPenFrame(rotation))
        lastPenDevice = info
        lastPenRotation = rotation
        lastPenDocument = document
        lastPenEpoch = epoch
        dispatch(obj("type" to "pen_input", "device" to info, "sample" to null), moving = true)
        return info
    }
    internal fun observePen(event: MotionEvent, rotation: Int) {
        calibrationMotion(event)
        for (index in 0 until event.pointerCount) {
            val tool = event.getToolType(index)
            if (tool != MotionEvent.TOOL_TYPE_STYLUS && tool != MotionEvent.TOOL_TYPE_ERASER) continue
            val info = registerPen(event, index, rotation)
            val id = pointerContactId(event, index)
            val action = event.actionMasked
            val inside = calibrationPenBounds?.contains(androidx.compose.ui.geometry.Offset(event.getX(index), event.getY(index))) == true
            if (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN) && index == event.actionIndex && inside) calibrationPenContact = id
            if (inside || calibrationPenContact == id) {
                val phase = when (action) {
                    MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> if (index == event.actionIndex) 1 else 2
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> if (android.os.Build.VERSION.SDK_INT >= 33 && event.flags and MotionEvent.FLAG_CANCELED != 0) 4 else 3
                    MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_HOVER_EXIT -> 4
                    MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> 0
                    else -> 2
                }
                val samples = DoubleArray((event.historySize + 1) * 9)
                packPointerSamples(event, index, phase, event.historySize, false, false, samples)
                for (offset in samples.indices step 9) dispatch(obj("type" to "pen_input", "device" to info,
                    "sample" to JSONArray((offset until offset + 9).map { samples[it] })), moving = true)
            }
            if (action in listOf(MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL)) calibrationPenContact = null
        }
    }
    internal var bootstrap by mutableStateOf<JSONObject?>(null)
        private set
    private var bootstrapForOwner: JSONObject? = null
    internal val languageTag get() = bootstrap?.getString("active_tag").orEmpty()
    private val languageWorker = java.util.concurrent.Executors.newSingleThreadExecutor()
    private var preferredLocales = emptyArray<String>()
    private fun refreshLanguage() {
        Native.languageRequest(handle, preferredLocales)?.let { serialized ->
            val request = JSONObject(serialized)
            languageWorker.execute {
                val started = System.nanoTime()
                val prepared = runCatching { Native.prepareLanguage(request.getString("language")) }
                if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) Log.i("CapyLanguage",
                    "language=${request.getString("language")} prepare_ms=${(System.nanoTime() - started) / 1e6}")
                if (!worker.post {
                    prepared.onSuccess { context ->
                        if (disposed || handle == 0L) Native.freeLanguage(context)
                        else {
                            Native.publishLanguage(handle, request.getLong("generation"), context, textComposition.active)
                            publish(true)
                        }
                    }.onFailure { Log.e("CapyCanvas", "Could not prepare UI language", it) }
                }) prepared.getOrNull()?.let { Native.freeLanguage(it) }
            }
        }
        Native.publishLanguage(handle, 0L, 0L, textComposition.active)
    }
    internal fun systemLocalesChanged(locales: android.os.LocaleList) {
        val tags = Array(locales.size()) { locales[it].toLanguageTag() }
        post { preferredLocales = tags; refreshLanguage(); publish(true) }
    }
    var snapshot by mutableStateOf<JSONObject?>(null)
        private set
    internal var scopes by mutableStateOf<Map<String, ScopePlot>>(emptyMap())
        private set
    private var scopePublication: Map<String, ScopePlot> = emptyMap()
    internal var workspaceManager by mutableStateOf<JSONObject?>(null)
        private set
    private var workspaceManagerKey: String? = null
    private val workspaceTick = object : Runnable {
        override fun run() {
            if (disposed || handle == 0L) return
            attempt(canvas = false) { refreshLanguage(); updateWorkspaceManager(obj("type" to "tick")); publish(false) }
            worker.postDelayed(this, 100)
        }
    }
    @androidx.annotation.Keep
    private fun onWorkspaceWake() = post { updateWorkspaceManager(obj("type" to "tick")); publish(true) }
    private fun updateWorkspaceManager(request: JSONObject) {
        val result = JSONObject(Native.workspace(handle, request.toString()).takeUnless { it == "null" } ?: "{}")
        if (result.optBoolean("refresh")) refreshChrome()
        if (result.optBoolean("wake")) wake()
        val text = result.objectOrNull("view")?.toString() ?: return
        if (text != workspaceManagerKey && text != "null") {
            workspaceManagerKey = text
            val view = JSONObject(text)
            main.post { workspaceManager = view }
        }
    }
    internal var workspaceNameCommit: (() -> Boolean)? = null
    internal fun workspaceInput(request: JSONObject) {
        if(request.optString("type") !in listOf("submit","cancel","dismiss","edit_switcher","refresh_switcher","focus","resume","suspend") && workspaceNameCommit?.invoke()==false)return
        post {updateWorkspaceManager(request); refreshChrome(); publish(true); wake()}
    }
    private var closingWorkspaceWindow = false
    // Main-thread window attachment survives the gap during configuration
    // recreation without retaining or finishing a retired Activity.
    private var attachedWindow = java.lang.ref.WeakReference<MainActivity>(null)
    private var finishWindowPending = false
    internal fun attachWindow(activity: MainActivity) {
        attachedWindow = java.lang.ref.WeakReference(activity)
        finishAttachedWindow()
    }
    internal fun detachWindow(activity: MainActivity) {
        if(attachedWindow.get() === activity) attachedWindow.clear()
    }
    private fun finishAttachedWindow() {
        val activity = attachedWindow.get() ?: return
        if(finishWindowPending && !activity.isChangingConfigurations && !activity.isDestroyed) {
            finishWindowPending = false
            activity.finish()
        }
    }
    internal fun closeWorkspaceWindow(failed: () -> Unit = {}) = post {
        if (closingWorkspaceWindow) return@post
        closingWorkspaceWindow = true
        updateWorkspaceManager(obj("type" to "suspend"))
        val check = object : Runnable {
            override fun run() {
                if (disposed || handle == 0L) return
                attempt(canvas = false) {
                    updateWorkspaceManager(obj("type" to "tick"))
                    val view = workspaceManagerKey?.let(::JSONObject)
                    if (view?.optBoolean("busy") == true) { worker.postDelayed(this, 20); return@attempt }
                    closingWorkspaceWindow = false
                    if (view == null || (view.isNull("error") && !view.optBoolean("dirty"))) main.post {
                        finishWindowPending = true
                        finishAttachedWindow()
                    } else main.post(failed)
                }
            }
        }
        worker.post(check)
    }
    internal var colorPreview by mutableStateOf<JSONObject?>(null)
        private set
    internal var colorEditor by mutableStateOf<ColorEditorRequest?>(null)
    internal var textureDialog by mutableStateOf<TextureDialogRequest?>(null)
    internal val paperPreviews = PaperPreviews(this)
    internal var keymapFile by mutableStateOf<JSONObject?>(null)
    private var modelSnapshot: JSONObject? = null // Native owner only.
    var surfaceReady by mutableStateOf(false)
        private set
    internal var cameraReadout by mutableStateOf(CameraReadout(100, 0))
        private set
    /** Exact camera zoom for the readout's field; only an open zoom menu reads it. */
    internal var cameraZoom by mutableFloatStateOf(1f)
        private set
    internal var cameraRotation by mutableFloatStateOf(0f)
        private set
    internal var cameraLocks by mutableStateOf(false to false)
        private set
    internal val canvasBar: JSONObject? get() = snapshot?.objectOrNull("state")?.objectOrNull("canvas_bar")
    internal var canvasBarGeometry by mutableStateOf<CanvasBarGeometry?>(null)
        private set
    private var canvasBarPresentation: CanvasBarPresentation? = null
    internal var canvasBarVisible by mutableStateOf(false)
        private set
    private var canvasBarHold = 0 // Native owner only.
    private inner class CanvasBarReturn(val context: String, val hold: Int) : Runnable {
        override fun run() {
            if (canvasBarReturn !== this) return
            canvasBarReturn = null
            dispatch(obj("type" to "reveal_canvas_bar", "context" to JSONObject(context), "hold" to hold))
        }
    }
    private var canvasBarReturn: CanvasBarReturn? = null
    internal fun holdCanvasBar(hold: Int) {
        canvasBarVisible = false
        val context = canvasBarGeometry?.context
        if (canvasBarReturn?.let { it.context == context && it.hold == hold } == true) return
        canvasBarReturn?.let(main::removeCallbacks)
        canvasBarReturn = null
        if (context != null && hold % 2 == 0) {
            val reveal = CanvasBarReturn(context, hold)
            canvasBarReturn = reveal
            main.postDelayed(reveal, catalog.optLong("canvas_bar_reappear_ms"))
        }
    }
    private fun applyCanvasBar(next: CanvasBarPresentation?) {
        val previous = canvasBarPresentation
        canvasBarPresentation = next
        canvasBarGeometry = next?.geometry
        if (next == null || next.geometry.bounds != null) {
            canvasBarReturn?.let(main::removeCallbacks)
            canvasBarReturn = null
            canvasBarVisible = next?.geometry?.bounds != null
        } else {
            canvasBarVisible = false
            if (previous?.geometry?.context != next.geometry.context || previous?.hold != next.hold) holdCanvasBar(next.hold)
        }
    }
    internal suspend fun glassPresented() = kotlinx.coroutines.suspendCancellableCoroutine<Unit> { continuation ->
        main.post { worker.post { worker.post { main.post { if (continuation.isActive) continuation.resumeWith(Result.success(Unit)) } } } }
    }
    private fun syncCanvasBar() {
        val hold = Native.canvasBarHold(handle)
        if (hold == canvasBarHold) return
        canvasBarHold = hold
        main.post { holdCanvasBar(hold) }
    }
    internal var surfaceOrigin = androidx.compose.ui.geometry.Offset.Zero
    private val overviewSlots = linkedMapOf<Any, JSONObject>() // UI thread; native owner receives immutable JSON.
    internal fun navigatorPlacement(key: Any, placement: JSONObject?) {
        if (overviewSlots[key]?.toString() == placement?.toString()) return
        if (placement == null) overviewSlots.remove(key) else overviewSlots[key] = placement
        val payload = JSONArray(overviewSlots.values.toList()).toString()
        post { Native.navigatorPlacements(handle, payload); wake() }
    }
    private val glassBoxes = linkedMapOf<Any, FloatArray>()
    private data class GlassVector(val shape: PanelVectorShape, val origin: androidx.compose.ui.geometry.Offset, val strength: Float)
    private val glassVectors = linkedMapOf<Any,GlassVector>()
    internal fun glassVector(key: Any, shape: PanelVectorShape?, origin: androidx.compose.ui.geometry.Offset, strength: Float) {
        val next=shape?.takeIf { strength>0f }?.let { GlassVector(it,origin,strength) }
        if (glassVectors[key]==next) return
        if (next==null) glassVectors.remove(key) else glassVectors[key]=next
        queueGlass()
    }
    internal val glassBoxesForTest get() = glassBoxes.values.toList()
    private val glassConnections = linkedMapOf<Any, String>()
    internal val glassConnectionsForTest get() = glassConnections.values.map(::JSONObject)
    private var bubbleGlassBoxes = emptyList<FloatArray>()
    private var bubbleGlassArcs = emptyList<FloatArray>()
    private var bubbleGlassColors = emptyList<FloatArray>()
    internal fun bubbleGlass(boxes: List<FloatArray>, arcs: List<FloatArray>, colors: List<FloatArray> = emptyList()) {
        fun same(a: List<FloatArray>, b: List<FloatArray>) = a.size == b.size && a.indices.all { a[it].contentEquals(b[it]) }
        if (same(bubbleGlassBoxes, boxes) && same(bubbleGlassArcs, arcs) && same(bubbleGlassColors, colors)) return
        bubbleGlassBoxes = boxes; bubbleGlassArcs = arcs; bubbleGlassColors = colors; queueGlass()
    }
    private var glassQueued = false
    internal fun glassBox(key: Any, box: FloatArray?, strength: Float = 1f) {
        val value=box?.takeIf { strength>0f }?.plus(strength)
        if (glassBoxes[key]?.contentEquals(value) == true || value == null && key !in glassBoxes) return
        if (value == null) glassBoxes.remove(key) else glassBoxes[key] = value
        queueGlass()
    }
    internal fun glassConnection(key: Any, connection: JSONObject?, scale: Float, strength: Float = 1f) {
        val entry = connection?.takeIf { strength>0f }?.let { obj("connection" to it, "scale" to scale,"strength" to strength).toString() }
        if (glassConnections[key] == entry) return
        if (entry == null) glassConnections.remove(key) else glassConnections[key] = entry
        queueGlass()
    }
    private fun queueGlass() {
        if (glassQueued) return
        glassQueued = true
        main.post {
            glassQueued = false
            val boxes = glassBoxes.values.toList(); val connections = glassConnections.values.toList()
            val vectors = glassVectors.values.toList()
            val bubbleBoxes = bubbleGlassBoxes; val bubbleArcs = bubbleGlassArcs; val bubbleColors = bubbleGlassColors
            post {
                fun rows(values: List<FloatArray>) = JSONArray(values.map { JSONArray(it.toList()) })
                val triangles=FloatArray(vectors.sumOf { it.shape.triangles.size }*8)
                var index=0
                for (v in vectors) for (t in v.shape.triangles) for (i in 0..7) {
                    triangles[index++]=when { i==7->v.strength; i==6->t[i]; else->t[i]+if(i%2==0)v.origin.x else v.origin.y }
                }
                val payload = obj("boxes" to rows(boxes), "connections" to JSONArray(connections.map(::JSONObject)),
                    "bubble_boxes" to rows(bubbleBoxes), "bubble_arcs" to rows(bubbleArcs), "bubble_colors" to rows(bubbleColors)).toString()
                Native.glassRegions(handle, payload, triangles); wake()
            }
        }
    }
    var catalog by mutableStateOf(JSONObject())
        private set
    internal var commandSearch by mutableStateOf<JSONObject?>(null)
        private set
    var failure by mutableStateOf<String?>(null)
        private set
    /** Host file and platform errors, shown in a dialog until acknowledged. */
    internal var dialogError by mutableStateOf<String?>(null)
        private set
    internal var dialogErrorTitle by mutableStateOf<String?>(null)
        private set
    /** The core's file and renderer error, shown once for each value it publishes. */
    internal var hostError by mutableStateOf<String?>(null)
        private set
    private var publishedHostError: String? = null
    internal var notice by mutableStateOf<CanvasNotice?>(null)
        private set
    private var publishedNotice: Long? = null
    private var noticeName = ""
    private val hideNotice = Runnable { notice = null }
    /** The failure the user is shown: a dialog, or a refused command's notice. */
    val actionError: String? get() = dialogError ?: notice?.takeIf { it.id == null }?.text
    // Native focus, not application state; prevents typing from invoking tools.
    var editingText = false
    internal var dividerFocus: Int? = null
    internal val textComposition = TextComposition()
    internal var toolbarEditorBounds: androidx.compose.ui.geometry.Rect? = null
    internal var headerKeyHandler: ((android.view.KeyEvent) -> Boolean)? = null
    internal var menuKeyHandler: ((android.view.KeyEvent) -> Boolean)? = null
    internal var numberKeyHandler: ((android.view.KeyEvent) -> Boolean)? = null
    private var platformPredictionAvailable: Boolean? = null
    internal val nativePredictionEnabled: Boolean
        get() = platformPredictionAvailable == true && (snapshot?.objectOrNull("state")?.objectOrNull("settings")?.let {
            it.optBoolean("feedback", true) && it.optBoolean("platform_prediction", true)
        } ?: true)
    internal fun updatePredictionAvailability(available: Boolean) {
        if (platformPredictionAvailable == available) return
        platformPredictionAvailable = available
        post { Native.predictionAvailability(handle, available); publish(true) }
    }
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("capy-canvas", Process.THREAD_PRIORITY_DISPLAY).apply { start() }
    private val worker = Handler(thread.looper)
    @Volatile internal var latinKeyMap: KeyCharacterMap? = null
        private set
    @Volatile internal var documentInputBlocked = false
        set(value) { field = value; lastPenDevice = null; calibrationPenContact = null }
    internal fun documentCanvasFailure(message: String?) { failure=message }
    internal val storage by lazy { AppStorage.of(application) }
    internal val drawingTabs = DrawingTabsController(this)
    internal val documents = DocumentController(this, application)
    internal val recovery = RecoveryController(this)
    private val saved = application.getSharedPreferences(preferencesName, 0)
    private val systemSplashRecord = application.getSharedPreferences("capy-launch-splash", 0)
    internal var systemSplash: String? = null
        private set
    internal fun recordSystemSplash(icon: String) = systemSplashRecord.edit().putString("icon", icon).apply()
    internal val homeScreenIcon = HomeScreenIcon(application, viewModelScope)
    private var handle = 0L
    internal val filterPreviewCache = FilterPreviewCache(this)
    internal val layerThumbnails = LayerThumbnails(this)
    internal val bundledPreviews = object : android.util.LruCache<String, androidx.compose.ui.graphics.ImageBitmap>(8 * 1024 * 1024) {
        override fun sizeOf(key: String, value: androidx.compose.ui.graphics.ImageBitmap) = value.width * value.height * 4
    }
    private var choreographer: Choreographer? = null
    private var attached = false
    private var currentSurface: Surface? = null
    private var awaitingSurfaceFrame = false
    @Volatile private var surfaceGeneration = 0
    @Volatile private var firstUiDraw = 0L
    @Volatile private var firstSurfaceReady = 0L
    private var disposed = false
    private var frameInterval = 8_333_333L
    private var snapshotAt = 0L
    private val publicationInterval = 33L
    private var lastCanvasReady = false
    private var startupCatalogFinished = false
    private var lastStartupStage = -1
    private val startupTimes = LongArray(4)
    private var documentEpoch = 0L
    private val measuredFrames = if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) LongArray(8192 * 18) else null
    private val measuredInputs = if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) LongArray(8192 * 7) else null
    private val frameCosts = if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) LongArray(11) else null
    private var frameCount = 0
    private var inputCount = 0
    private val measuredPublications = if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) LongArray(8192 * 4) else null
    private var publicationCount = 0
    private var panelContentChanges = 0L
    private var snapshotAttempts = 0L
    private var snapshotsPublished = 0L
    private var workspaceUpdatesPublished = 0L
    internal var workspaceGeometry by mutableStateOf<WorkspaceGeometry?>(null)
        private set
    internal var lastWorkspaceGroup: Pair<Int, androidx.compose.ui.geometry.Rect>? = null
        private set
    /** Focused native color buttons own Space/Enter instead of canvas shortcuts. */
    internal var colorControlFocus: Any? = null
    /** Focused interval handles own their native adjustment keys. */
    internal var rangeControlFocus: Any? = null
    internal var pointControlFocus: Any? = null
    internal var pickerPopupOpen = false
    internal var restartingWindow = false
    private var workspaceContentRevision = -1L
    private var workspaceModelRevision = -1L // Main thread: model required by the geometry.
    internal var workspaceRevision = -1L
        private set
    private var lastWorkspaceUpdate: WorkspacePublication? = null // Native owner only.
    internal fun beginWorkspaceGesture() { lastWorkspaceGroup = null }
    private var cameraUpdatesPublished = 0L
    // Buffers have one owner: input callback -> render task -> this bounded pool.
    // A backlog may allocate extra buffers, but no input is dropped or overwritten.
    private val pointerBuffers = ArrayBlockingQueue<DoubleArray>(8)
    @Volatile private var pointerAllocations = 0L
    private val suppressedContacts = mutableSetOf<Long>()

    init {
        PhotoReader.context = application
        SystemMemory.attach(application)
        worker.post {
            attempt {
                latinKeyMap = runCatching { KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD) }.getOrNull()
                val workspaces = storage.workspaces.absolutePath
                val savedSettings = runCatching { saved.getString("settings", null).orEmpty() }.getOrElse {
                    Log.e("CapyCanvas", "Could not read saved settings", it); ""
                }
                val locales = application.resources.configuration.locales.let { languages ->
                    Array(languages.size()) { languages[it].toLanguageTag() }
                }
                preferredLocales = locales
                val shownSplash = runCatching { systemSplashRecord.getString("icon", null) }.getOrNull()
                val launch = JSONObject(Native.bootstrap(savedSettings, locales))
                bootstrapForOwner = launch
                main.post { systemSplash = shownSplash; bootstrap = launch }
                handle = Native.create(savedSettings, locales, screen?.toString().orEmpty(), BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK)
                Native.setWake(handle, this@CanvasHost)
                choreographer = Choreographer.getInstance()
                attempt(canvas = false) {
                    updateWorkspaceManager(obj("type" to "start", "directory" to workspaces))
                    worker.post(workspaceTick)
                }
                val value = JSONObject(Native.query(handle, obj("type" to "catalog").toString()))
                main.post { catalog = value }
                publish(true)
            }
        }
    }
    private fun attempt(canvas: Boolean = true, block: () -> Unit) {
        try { block() } catch (e: Exception) {
            Log.e("CapyCanvas", "Native canvas operation failed", e)
            main.post {
                if (canvas) failure = e.message ?: e.toString()
                else notice = CanvasNotice(null, noticeName, e.toString(), emptyList())
            }
        }
    }
    private fun post(canvas: Boolean = false, block: () -> Unit) {
        worker.post { if (!disposed && handle != 0L) attempt(canvas, block) }
    }
    // Coalesce window UI traffic without serializing another input/model batch.
    private val shaderInputPending = java.util.concurrent.atomic.AtomicBoolean()
    internal fun shaderInput() {
        if (shaderInputPending.compareAndSet(false, true)) worker.post {
            shaderInputPending.set(false)
            if (!disposed && handle != 0L) Native.shaderInput(handle)
        }
    }
    private val sliderInputs = java.util.concurrent.ConcurrentHashMap<Pair<String, String>, JSONObject>()
    internal fun sliderEdit(context: JSONObject, setting: String, value: Float) {
        val key = context.toString() to setting
        val action = obj("type" to "toolbar_edit", "context" to context,
            "action" to obj("type" to "set_tool_setting", "id" to setting, "value" to value))
        if (sliderInputs.put(key, action) == null) post {
            val latest = sliderInputs.remove(key) ?: return@post
            if (!documentInputBlocked) dispatchOwned(latest, moving = true)
        }
    }
    internal fun sliderReleased(published: () -> Unit) = post { publish(true); wake(); main.post { published() } }
    internal suspend fun <T> withNative(block: (Long) -> T): T = kotlin.coroutines.suspendCoroutine { continuation ->
        if (!worker.post {
            val result = runCatching { check(!disposed && handle != 0L) { bootstrapForOwner?.getString("editor_closed").orEmpty() }; block(handle) }
            main.post { continuation.resumeWith(result) }
        }) continuation.resumeWith(Result.failure(IllegalStateException(bootstrapForOwner?.getString("editor_closed"))))
    }
    internal fun canvasChanged() = post { publish(false); wake() }
    internal fun documentChanged(complete: () -> Unit = {}) = post {
        refreshChrome(); publish(true); wake(); main.post { drawingTabs.refresh(); complete() }
    }
    internal fun reportActionError(message: String,title:String?=null) { dialogErrorTitle=title;dialogError = message }
    fun clearActionError() { dialogError = null;dialogErrorTitle=null }
    internal fun dismissHostError() { hostError = null }
    /** Accept runs the core's action; declining, or the timeout, dismisses it. */
    internal fun answerNotice(shown: CanvasNotice, accept: Boolean, action: String? = null) {
        if (notice !== shown) return
        notice = null
        val id = shown.id ?: return
        val answer = obj("type" to "notice", "id" to id, "accept" to accept, "action" to (action ?: JSONObject.NULL))
        if (accept) dispatch(answer)
        else post { runCatching { Native.dispatch(handle, answer.toString()) }; publish(true) }
    }
    private fun publishNotice(published: JSONObject?) {
        val id = published?.getLong("id")
        if (id == publishedNotice && notice?.id != id) return
        publishedNotice = id
        notice = published?.let { notice ->
            val actions = notice.optJSONArray("actions")
            noticeName = notice.getString("name")
            CanvasNotice(id, noticeName, notice.getString("text"), (0 until (actions?.length() ?: 0)).map { index ->
                val action = actions!!.getJSONObject(index)
                CanvasNoticeAction(action.getString("id"), action.getString("label"), action.getBoolean("enabled"), action.optBoolean("accent"), action.nullableString("reason"))
            })
        }
            ?: notice?.takeIf { it.id == null }
    }
    private fun publishHostError(error: String?) {
        if (error == publishedHostError) return
        publishedHostError = error
        hostError = error
    }
    internal val dialogFocus = mutableListOf<androidx.compose.ui.focus.FocusRequester>()
    internal val dialogKeys = mutableListOf<(android.view.KeyEvent) -> Boolean>()
    internal val dialogKeyHandler get() = dialogKeys.lastOrNull()
    private val presentedDialogs = mutableSetOf<Any>()
    internal var dialogOpen by mutableStateOf(false)
        private set
    internal fun dialogPresented(dialog: Any, presented: Boolean) {
        if (presented) presentedDialogs.add(dialog) else presentedDialogs.remove(dialog)
        val open = presentedDialogs.isNotEmpty()
        if (open == dialogOpen) return
        dialogOpen = open
        post { Native.launchInteraction(handle, open); publish(true); wake() }
    }
    internal fun commandFocus() = if (editingText || dialogKeyHandler != null) "text" else if (palettes.focus != null) "palette" else "canvas"
    fun dispatch(action: JSONObject, moving: Boolean = false, published: (() -> Unit)? = null) {
        // Capture the editor owner before a menu action opens a native dialog.
        val focus = if (action.optString("type") == "invoke" && action.optString("command") == "search_commands") commandFocus() else null
        post {
            val type=action.optString("type")
            val phone = action.objectOrNull("action")?.takeIf { type == "phone" }
            val retirement = phone?.optString("kind") == "capy_drop" || phone?.let { it.optString("kind") == "slider" && it.optString("phase") == "cancel" } == true
            if(documentInputBlocked && !retirement && !type.startsWith("measure_") && type !in listOf("reveal_canvas_bar", "complete_request", "system_theme_changed", "system_motion_changed", "window_fullscreen", "pen_input")) return@post
            dispatchOwned(action, moving, published, focus)
        }
    }
    internal fun reportPhoneMetrics(insets: JSONArray, corners: JSONArray, keyboard: Float) = post {
        dispatchOwned(obj("type" to "phone", "action" to obj("kind" to "metrics", "insets" to insets, "corners" to corners, "keyboard" to keyboard,
            "native" to JSONArray(listOf(0, 0)), "native_counts" to JSONArray(listOf(0, 0)), "movable" to false)))
    }
    private fun dispatchOwned(action: JSONObject, moving: Boolean = false, published: (() -> Unit)? = null, focus: String? = null) {
        val type = action.optString("type")
        val tracing = android.os.Trace.isEnabled()
        if (tracing) android.os.Trace.beginSection("capy.action." + type + "." + action.optString("command"))
        try {
            if (focus != null) Native.dispatch(handle, obj("type" to "command_search", "action" to obj("type" to "focus", "focus" to focus)).toString())
            Native.dispatch(handle, action.toString())
        }
        finally { if (tracing) android.os.Trace.endSection() }
        refreshLanguage()
        refreshChrome()
        if (type == "pen_input" || moving) {
            if (!framePublicationQueued) { framePublicationQueued = true; choreographer?.postFrameCallback(framePublication) }
            if (moving) wake()
        } else { publish(true); wake() }
        if (published != null) main.post { published() }
    }
    private var framePublicationQueued = false
    private val framePublication = Choreographer.FrameCallback {
        framePublicationQueued = false
        if (!disposed && handle != 0L) attempt(canvas = false) { publish(true) }
    }
    private data class WorkspacePresentation(val preview: JSONObject?, val reply: (Any?) -> Unit)
    private var workspacePresentation: WorkspacePresentation? = null // Native owner only.
    private val workspaceFrame = Choreographer.FrameCallback {
        val presentation = workspacePresentation
        workspacePresentation = null
        if (presentation != null && !disposed) attempt(canvas = false) { presentWorkspace(presentation) }
    }
    private fun presentWorkspace(presentation: WorkspacePresentation) {
        refreshChrome()
        publish(true)
        val value = lastWorkspaceUpdate?.hint
        if (presentation.preview != null) main.post { presentation.reply(value) }
        wake()
    }
    internal fun workspaceGesture(actions: List<JSONObject>, preview: JSONObject? = null, moving: Boolean = false, reply: (Any?) -> Unit = {}) = post {
        // Preserve every movement for tear-off/cancellation/history. Present the
        // latest result once per display frame; incoming moves do not postpone it.
        actions.forEach { Native.dispatch(handle, it.toString()) }
        val presentation = WorkspacePresentation(preview, reply)
        if (moving) {
            if (workspacePresentation == null) choreographer?.postFrameCallback(workspaceFrame)
            workspacePresentation = presentation
        } else {
            choreographer?.removeFrameCallback(workspaceFrame)
            workspacePresentation = null
            presentWorkspace(presentation)
        }
    }
    private var edgeTab: JSONObject? = null // Native owner only.
    internal fun edgeContact(input: JSONObject, tab: JSONObject? = null, reply: (JSONObject) -> Unit = {}) = post {
        val value = JSONObject(Native.input(handle, input.toString()))
        val phase = input.getString("phase")
        val handled = value.optBoolean("handled")
        val deferred = edgeTab
        edgeTab = if (phase == "down" && value.optBoolean("edge_select_on_release")) tab else deferred?.takeIf { phase == "move" && !handled }
        val select = if (phase == "down") tab?.takeIf { edgeTab == null } else deferred?.takeIf { phase == "up" && !handled }
        select?.let { Native.dispatch(handle, it.toString()) }
        main.post { reply(value) }
        if (phase == "move" && handled) {
            if (workspacePresentation == null) choreographer?.postFrameCallback(workspaceFrame)
            workspacePresentation = WorkspacePresentation(null) {}
        } else if (handled || select != null) {
            choreographer?.removeFrameCallback(workspaceFrame)
            workspacePresentation = null
            presentWorkspace(WorkspacePresentation(null) {})
        }
    }
    fun invoke(command: String) = dispatch(obj("type" to "invoke", "command" to command))
    fun customize(action: JSONObject) = dispatch(obj("type" to "customize", "action" to action))
    fun preference(action: JSONObject) = dispatch(obj("type" to "preferences", "action" to action))
    fun query(query: JSONObject, reply: (Any?) -> Unit) = post {
        val tracing = android.os.Trace.isEnabled()
        if (tracing) android.os.Trace.beginSection("capy.query." + query.optString("type"))
        try {
            val serialized = Native.query(handle, query.toString())
            if (Native.renderingPending(handle)) wake()
            if (tracing) android.os.Trace.beginSection("capy.query.parse")
            val value = try { org.json.JSONTokener(serialized).nextValue() }
                finally { if (tracing) android.os.Trace.endSection() }
            main.post { reply(if (value == JSONObject.NULL) null else value) }
        } finally { if (tracing) android.os.Trace.endSection() }
    }
    internal fun revealPanel(panel: String) = post {
        Native.query(handle, obj("type" to "reveal_panel", "panel" to panel).toString())
        refreshChrome(); publish(true); wake()
    }
    internal fun paletteAction(action: JSONObject, dryRun: Boolean = false, reply: (String?) -> Unit = {}) = post {
        val result = JSONObject(Native.query(handle, obj("type" to "palette_action", "action" to action, "dry_run" to dryRun).toString()))
        if (!dryRun) { refreshChrome(); publish(true); wake() }
        main.post { reply(result.optString("error").takeUnless { result.isNull("error") }) }
    }
    /** Validate and apply on the same native owner turn. A delayed main-thread
     * reply must never apply an old drop after Done, cancellation or a switch. */
    internal fun headerAction(request: JSONObject) = post {
        val value = org.json.JSONTokener(Native.query(handle, obj("type" to "header", "request" to request).toString())).nextValue()
        if (value is JSONObject) {
            Native.dispatch(handle, value.toString())
            refreshChrome(); publish(true); wake()
        }
    }
    internal fun filterPreviews(query: JSONObject, reply: (FilterPreviewReply?) -> Unit) = post {
        try {
            val status = JSONObject(Native.query(handle, query.toString()))
            val atlas = Native.takeFilterPreviews(handle)
            val response = FilterPreviewReply(status, atlas?.let { JSONArray(it[0] as String) }, atlas?.get(1) as? ByteArray)
            main.post { reply(response) }
        } catch (e: Exception) {
            Log.w("CapyCanvas", "Filter previews unavailable", e)
            main.post { reply(null) }
        }
    }
    internal fun toolbarStamp(context: JSONObject?, knownRequest: Long, reply: (Array<Any>?) -> Unit) = post {
        val response = Native.toolbarStamp(handle, context?.toString().orEmpty(), knownRequest)
        if (Native.renderingPending(handle)) wake()
        main.post { reply(response) }
    }
    internal fun brushPadStamp(knownRequest: Long, reply: (Array<Any>?) -> Unit) = post {
        val response = runCatching { Native.brushPadStamp(handle, knownRequest) }.getOrNull()
        if (Native.renderingPending(handle)) wake()
        main.post { reply(response) }
    }
    internal fun brushSwatch(id: Int, knownRequest: Long, reply: (Array<Any>?) -> Unit) = post {
        val response = runCatching { Native.brushSwatch(handle, id, knownRequest) }.getOrNull()
        if (Native.renderingPending(handle)) wake()
        main.post { reply(response) }
    }
    internal suspend fun tipPreview(id: String): ByteArray? =
        tipPreviews.get(id) ?: runCatching { withNative { Native.tipPreview(it, id) } }.getOrNull()?.also { tipPreviews.put(id, it) }
    internal suspend fun texturePreview(id: String): ByteArray? =
        texturePreviews.get(id) ?: runCatching { withNative { Native.texturePreview(it, id) } }.getOrNull()?.also { texturePreviews.put(id, it) }
    internal suspend fun brushMenu(id: Int): JSONObject? =
        runCatching { withNative { JSONObject(Native.brushMenu(it, id)) } }.getOrNull()
    internal suspend fun checkBrushName(id: Int, name: String): String? =
        runCatching { withNative { Native.checkBrushName(it, id, name) } }.getOrNull()
    internal fun setBrushSettingsFocus(focused: Boolean) {
        if (brushSettingsFocused == focused) return
        brushSettingsFocused = focused
        if (snapshot?.objectOrNull("state")?.objectOrNull("brush_settings") != null) {
            dispatch(obj("type" to "brush_settings", "action" to obj("type" to "focus", "focused" to focused)))
        }
    }
    fun input(input: JSONObject, reply: ((JSONObject) -> Unit)? = null) = post {
        if(documentInputBlocked && input.optString("type") in listOf("key_down", "scroll")) return@post
        val value = JSONObject(Native.input(handle, input.toString()))
        if (reply != null) main.post { reply(value) }
        // Discrete key actions must publish immediately even when the previous
        // focus event was inside the camera/pointer publication interval.
        publish(input.optString("type") in listOf("key", "pen_button") && (value.optJSONObject("change")?.optInt("regions", 0) ?: 0) != 0)
        wake()
    }
    // These are presentation facts, supplied by native widgets. Rust owns Zen
    // visibility and the rules for dismissing/pinning expanded panels.
    private var chromeFacts = obj("held" to false, "dragging" to false, "popup_open" to false)
    private var logicalWidth = 1f
    private var logicalHeight = 1f
    private var surfaceDensity = 1f
    private val panelVectorCache = PanelVectorCache()
    private var publishedWorkspaceLayout: JSONObject? = null
    internal var panelVectorSurfaces by mutableStateOf<Map<Int, PanelVectorShape>>(emptyMap())
        private set
    internal var panelVectorColumns by mutableStateOf<List<PanelVectorColumn>>(emptyList())
        private set
    private fun applyPanelVectors(geometry: PanelVectorGeometry) {
        panelVectorSurfaces = geometry.surfaces
        panelVectorColumns = geometry.columns
    }
    fun chrome(event: JSONObject, facts: JSONObject? = null, reply: ((JSONObject) -> Unit)? = null) = post {
        if (facts != null) chromeFacts = facts
        val result = JSONObject(Native.input(handle, chromeInput(event).toString()))
        if (reply != null) main.post { reply(result) }
        publish(true)
    }
    private fun chromeInput(event: JSONObject) = obj("type" to "chrome", "event" to event,
        "facts" to chromeFacts, "viewport" to JSONArray(listOf(logicalWidth, logicalHeight)))
    private fun refreshChrome() { Native.input(handle, chromeInput(obj("kind" to "refresh")).toString()) }

    internal fun displayInfo(available:Boolean) = post {
        Native.displayInfo(handle,available);publish(true);wake()
    }
    internal fun displayRefresh(hertz: Float) = post {
        frameInterval = presentationInterval(hertz)
        Native.displayRefresh(handle, hertz)
    }
    private fun presentationInterval(hertz: Float) = (1_000_000_000.0 / hertz.coerceAtLeast(30f)).toLong()
    internal fun screenInfo(name:String,wide:Boolean,panelWide:Boolean,hdr:Boolean,peak:Float) = post {
        Native.screenInfo(handle,name,wide,panelWide,hdr,peak);publish(true);wake()
    }

    fun attach(surface: Surface, width: Int, height: Int, density: Float, refreshRate: Float) {
        currentSurface=surface
        if(documentInputBlocked) {
            main.postDelayed({if(currentSurface===surface&&surface.isValid)attach(surface,width,height,density,refreshRate)},16)
            return
        }
        proof.resume()
        hdr.resume()
        filterPreviewCache.resume()
        currentSurface = surface
        surfaceReady = false
        val generation = ++surfaceGeneration
        post(canvas = true) {
            activeSurfaceGeneration = generation
            logicalWidth = width / density; logicalHeight = height / density; surfaceDensity = density
            frameInterval = presentationInterval(refreshRate)
            Native.resize(handle, width, height, density)
            touchPolicy()
            // Sizing computes the toolbars/panels without a GPU. Publish their layout
            // before device creation or even the first compositing shader can block.
            publish(true)
            if (generation == surfaceGeneration && surface.isValid) {
                if (BuildConfig.DEBUG) beforeGpuAttachForTest?.invoke()
                Log.i("CapyStartup", "gpu_attach boot_ns=${SystemClock.elapsedRealtimeNanos()}")
                Native.attach(handle, surface)
                attached = true
                awaitingSurfaceFrame = true
                main.post { failure = null }
                publish(true)
                wake()
            }
        }
    }
    fun restartCanvas() {
        val surface = currentSurface ?: return
        surfaceReady = false
        post(canvas = true) {
            Native.resetGpu(handle)
            check(surface.isValid) { "The canvas surface is unavailable" }
            Native.attach(handle, surface)
            attached = true; awaitingSurfaceFrame = true; startupCatalogFinished = false
            main.post { failure = null }
            publish(true); wake()
        }
    }
    private var activeSurfaceGeneration = 0 // Render Looper only.
    private fun touchPolicy() {
        val configuration = android.view.ViewConfiguration.get(getApplication<Application>())
        val metrics = getApplication<Application>().resources.displayMetrics
        Native.touchPolicy(handle, android.view.ViewConfiguration.getLongPressTimeout(), configuration.scaledTouchSlop.toFloat(), metrics.ydpi)
    }
    fun resize(width: Int, height: Int, density: Float) = post {
        logicalWidth = width / density; logicalHeight = height / density; surfaceDensity = density
        Native.resize(handle, width, height, density)
        touchPolicy()
        publish(true)
        wake()
    }
    /** SurfaceHolder requires rendering to have stopped before this callback
     * returns. This wait is only at surface teardown, never in an input/frame. */
    fun detach() {
        proof.pause()
        hdr.pause()
        filterPreviewCache.pause()
        currentSurface = null
        surfaceReady = false
        ++surfaceGeneration
        val stopped = CountDownLatch(1)
        if (!worker.post {
            try {
                worker.removeCallbacks(renderFrame)
                renderQueued = false
                renderDelayed = false
                if (handle != 0L) { attached = false; Native.detach(handle) }
            }
            finally { stopped.countDown() }
        }) return // The owning thread has already destroyed the native session.
        if (!stopped.await(10, TimeUnit.SECONDS)) Log.w("CapyCanvas", "Canvas surface detach is waiting for a long worker task")
    }
    fun pointerBuffer(size: Int): DoubleArray {
        val buffer = pointerBuffers.poll()
        if (buffer != null && buffer.size >= size) return buffer
        if (BuildConfig.DEBUG) pointerAllocations++
        return DoubleArray(maxOf(16, Integer.highestOneBit(size - 1) shl 1))
    }
    fun pointer(id: Long, tool: Int, button: Int, samples: DoubleArray, count: Int, predicted: Boolean = false, deviceFlags: Int = 0) {
        val arrival = System.nanoTime()
        val accepted = worker.post {
            try {
                if (disposed || handle == 0L) return@post
                attempt {
                    val started = System.nanoTime()
                    android.os.Trace.setCounter("Capy input queue ns", started - arrival)
                    android.os.Trace.setCounter("Capy input age ns", started - samples[count - 2].toLong())
                    android.os.Trace.setCounter("Capy input samples", (count / 9).toLong())
                    val phase = samples[count - 1].toInt()
                    val refining = phase == 1 && measuredInputs != null &&
                        JSONObject(Native.displayStatus(handle)).optBoolean("pending_composition")
                    if (phase == 1 && !predicted) main.post(hideNotice)
                    if (phase == 1 && !predicted) {
                        val event = obj("kind" to "contact", "canvas" to true,
                            "position" to JSONArray(listOf(samples[0] / surfaceDensity, samples[1] / surfaceDensity)))
                        val reply = JSONObject(Native.input(handle, chromeInput(event).toString()))
                        if (reply.optBoolean("handled")) suppressedContacts.add(id)
                    }
                    if (id !in suppressedContacts) Native.pointer(handle, id, tool, button, samples, count, predicted, deviceFlags)
                    if (!predicted) syncCanvasBar()
                    if (phase == 3 || phase == 4) suppressedContacts.remove(id)
                    if (!predicted && measuredInputs != null && inputCount < 8192) {
                        val offset = inputCount++ * 7
                        measuredInputs[offset] = samples[count - 2].toLong()
                        measuredInputs[offset + 1] = arrival
                        measuredInputs[offset + 2] = started
                        measuredInputs[offset + 3] = System.nanoTime() - started
                        measuredInputs[offset + 4] = (count / 9).toLong()
                        measuredInputs[offset + 5] = phase.toLong()
                        measuredInputs[offset + 6] = if (refining) 1 else 0
                    }
                    wake()
                }
            } finally { pointerBuffers.offer(samples) }
        }
        if (!accepted) pointerBuffers.offer(samples)
    }
    fun scroll(x: Float, y: Float, dx: Float, dy: Float, zoom: Boolean, horizontal: Boolean) = post {
        Native.scroll(handle, x, y, dx * 40, dy * 40, zoom, horizontal)
        wake()
    }
    private var renderQueued = false
    private var renderDelayed = false
    private var renderGeneration = 0
    private val renderFrame = Runnable {
        renderQueued = false
        renderDelayed = false
        if (attached && !disposed && renderGeneration == activeSurfaceGeneration && activeSurfaceGeneration == surfaceGeneration) {
            val now = System.nanoTime()
            draw(now, now + frameInterval)
        }
    }
    @androidx.annotation.Keep
    private fun onNativeWake() { post { wake() } }
    private fun wake(retryDelay: Long = 0L) {
        if (!attached) return
        if (renderQueued) {
            // New input needn't wait for a previously scheduled GPU/startup retry.
            if (retryDelay == 0L && renderDelayed) {
                worker.removeCallbacks(renderFrame)
                renderDelayed = false
                worker.post(renderFrame)
            }
            return
        }
        renderQueued = true
        renderDelayed = retryDelay > 0L
        renderGeneration = activeSurfaceGeneration
        if (renderDelayed) worker.postDelayed(renderFrame, retryDelay) else worker.post(renderFrame)
    }
    private fun draw(frameTime: Long, expectedPresentation: Long) {
        if (!attached || disposed) return
        attempt {
            android.os.Trace.beginSection("capy.callback")
            try {
                val start = System.nanoTime()
                val threadStart = if (measuredFrames != null) android.os.Debug.threadCpuTimeNanos() else 0L
                val delay = Native.frame(handle, start, expectedPresentation.coerceAtLeast(start))
                if (awaitingSurfaceFrame && Native.surfaceReady(handle)) {
                    awaitingSurfaceFrame = false
                    val generation = activeSurfaceGeneration
                    main.post {
                        if (generation == surfaceGeneration) {
                            surfaceReady = true
                            if (firstSurfaceReady == 0L) {
                                firstSurfaceReady = SystemClock.elapsedRealtimeNanos()
                                Log.i("CapyStartup", "surface_ready boot_ns=$firstSurfaceReady")
                            }
                        }
                    }
                }
                val elapsed = System.nanoTime() - start
                if (frameCosts != null) Native.frameCost(handle, frameCosts)
                val publicationStart = if (measuredFrames != null) System.nanoTime() else 0L
                // Shader warmup needs polling, not hundreds of empty presents/s.
                val paced = if (lastStartupStage < 2) (frameInterval / 1_000_000).coerceAtLeast(1L) else 1L
                if (delay == 0L || awaitingSurfaceFrame) wake(paced) else if (delay > 0L) wake(delay)
                if (!framePublicationQueued) publish(delay != 0L)
                if (!startupCatalogFinished && lastCanvasReady) {
                    Native.finishStartupCatalog(handle)
                    startupCatalogFinished = true
                    wake()
                }
                if (measuredFrames != null && frameCount < 8192) {
                    val end = System.nanoTime()
                    val offset = frameCount++ * 18
                    measuredFrames[offset] = frameTime
                    measuredFrames[offset + 1] = start
                    measuredFrames[offset + 2] = elapsed
                    measuredFrames[offset + 3] = expectedPresentation
                    frameCosts!!.copyInto(measuredFrames, offset + 4, 0, 5)
                    frameCosts.copyInto(measuredFrames, offset + 11, 5, 11)
                    measuredFrames[offset + 9] = end - publicationStart
                    measuredFrames[offset + 10] = end - start
                    measuredFrames[offset + 17] = android.os.Debug.threadCpuTimeNanos() - threadStart
                }
            } finally { android.os.Trace.endSection() }
        }
    }
    /** Debug-build measurement only. CPU submission is deliberately not labelled
     * GPU completion or on-screen presentation; collect compositor data separately. */
    fun measurements(reset: Boolean = false, reply: (JSONObject) -> Unit) = post {
        fun rows(data: LongArray?, count: Int, width: Int) = JSONArray().apply {
            if (data != null) repeat(count) { row -> put(JSONArray().apply { repeat(width) { col -> put(data[row * width + col]) } }) }
        }
        val report = obj("startup_boot_ns" to JSONArray(startupTimes.toList()),
            "ui_first_draw_boot_ns" to firstUiDraw, "surface_ready_boot_ns" to firstSurfaceReady,
            "frames" to rows(measuredFrames, frameCount, 18),
            "inputs" to rows(measuredInputs, inputCount, 7),
            "snapshot_attempts" to snapshotAttempts, "snapshots_published" to snapshotsPublished,
            "camera_updates_published" to cameraUpdatesPublished,
            "workspace_updates_published" to workspaceUpdatesPublished,
            "publications" to rows(measuredPublications, publicationCount, 4),
            "publication_fields" to JSONArray(listOf("native_ns", "parse_ns", "prepare_ns", "utf16_units")),
            "panel_content_changes" to panelContentChanges,
            "pointer_allocations" to pointerAllocations,
            "frame_fields" to JSONArray(listOf("vsync_ns", "start_ns", "cpu_render_present_ns", "expected_presentation_ns", "paint_ns", "acquire_ns", "viewport_ns", "queue_present_ns", "poll_ns", "publish_schedule_ns", "cpu_callback_ns", "prepare_ns", "committed_paint_ns", "capture_ns", "prediction_ns", "composition_ns", "submission_ns", "owner_thread_cpu_ns")),
            "input_fields" to JSONArray(listOf("event_ns", "arrival_ns", "worker_start_ns", "cpu_input_ns", "sample_count", "phase", "pending_composition")))
        if (reset) { publicationCount = 0; panelContentChanges = 0; frameCount = 0; inputCount = 0; snapshotAttempts = 0; snapshotsPublished = 0; cameraUpdatesPublished = 0; workspaceUpdatesPublished = 0 }
        main.post { reply(report) }
    }
    internal fun recordUiDraw() {
        if (firstUiDraw == 0L) {
            firstUiDraw = SystemClock.elapsedRealtimeNanos()
            Log.i("CapyStartup", "ui_first_draw boot_ns=$firstUiDraw")
        }
    }
    private fun publish(force: Boolean) {
        syncCanvasBar()
        val now = SystemClock.uptimeMillis()
        if (!force && now - snapshotAt < publicationInterval) return
        snapshotAt = now
        if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) snapshotAttempts++
        val publicationStart = if (measuredPublications != null) System.nanoTime() else 0L
        val tracing = android.os.Trace.isEnabled()
        if (tracing) android.os.Trace.beginSection("capy.publish.native")
        val serialized = try { Native.modelUpdate(handle) } finally { if (tracing) android.os.Trace.endSection() } ?: return
        val nativeEnd = if (measuredPublications != null) System.nanoTime() else 0L
        val previousModel = modelSnapshot
        if (tracing) android.os.Trace.beginSection("capy.publish.parse")
        val packet: JSONObject
        val next = try {
            packet = JSONObject(serialized)
            if (!packet.has("model_update")) {
                if (packet.has("state") && previousModel != null) shareModel(previousModel, packet) as JSONObject else packet
            } else applyModelUpdate(checkNotNull(previousModel), packet)
        } finally { if (tracing) android.os.Trace.endSection() }
        if (next.has("state")) modelSnapshot = next
        val parsedEnd = if (measuredPublications != null) System.nanoTime() else 0L
        next.objectOrNull("layout")?.let { layout ->
            val retained = shareModel(publishedWorkspaceLayout, layout) as JSONObject
            publishedWorkspaceLayout = retained
            next.put("layout", retained)
        }
        fun recordPublication() {
            if (measuredPublications != null && publicationCount < 8192) {
                val offset = publicationCount++ * 4
                measuredPublications[offset] = nativeEnd - publicationStart
                measuredPublications[offset + 1] = parsedEnd - nativeEnd
                measuredPublications[offset + 2] = System.nanoTime() - parsedEnd
                measuredPublications[offset + 3] = serialized.length.toLong()
            }
        }
        if (!next.has("state") && next.has("command_search")) {
            recordPublication()
            main.post {
                commandSearch = next.objectOrNull("command_search")
                snapshot?.getJSONObject("state")?.apply {
                    put("command_search", next.get("command_search")); put("revision", next.getLong("revision"))
                }
            }
            return
        }
        val geometry = next.objectOrNull("workspace_update")?.let(WorkspacePublication::read)
        val vectorSurfaces = next.objectOrNull("layout")?.let { panelVectorCache.prepare(it, surfaceDensity, Native.panelVectors(handle), handle) }
        if (geometry != null) lastWorkspaceUpdate = geometry
        if (!next.has("state") && next.has("layout") && geometry != null) {
            workspaceUpdatesPublished++
            val contentRevision = next.getJSONObject("workspace_update").getLong("content_revision")
            recordPublication()
            main.post {
                val model = snapshot ?: return@post
                if (contentRevision != workspaceContentRevision || geometry.revision < workspaceRevision) return@post
                androidx.compose.runtime.snapshots.Snapshot.withMutableSnapshot {
                vectorSurfaces?.let(::applyPanelVectors)
                model.put("layout", next.getJSONObject("layout"))
                model.put("panel_measurements", next.getJSONArray("panel_measurements"))
                model.put("workspace_update", next.getJSONObject("workspace_update"))
                val camera = next.getJSONObject("camera")
                model.getJSONObject("state").apply {
                    put("camera", camera); put("revision", geometry.revision)
                    val workspace = getJSONObject("workspace").copy()
                    val layout = workspace.getJSONObject("layout").copy()
                    val patch = next.getJSONObject("workspace_layout")
                    patch.keys().forEach { layout.put(it, patch.get(it)) }
                    put("workspace", workspace.put("layout", layout))
                }
                workspaceModelRevision = geometry.modelRevision
                applyWorkspacePublication(geometry)
                updateCameraReadout(camera)
                }
            }
            return
        }
        if (!next.has("state") && geometry != null) {
            workspaceUpdatesPublished++
            recordPublication()
            main.post {
                next.objectOrNull("color_preview")?.let { colorPreview = it }
                applyWorkspacePublication(geometry)
                next.objectOrNull("camera")?.let { camera ->
                    snapshot?.getJSONObject("state")?.put("camera", camera)
                    updateCameraReadout(camera)
                }
            }
            return
        }
        next.objectOrNull("camera")?.let { camera ->
            if (BuildConfig.DEBUG) cameraUpdatesPublished++
            recordPublication()
            main.post {
                snapshot?.getJSONObject("state")?.apply {
                    put("camera", camera)
                    put("revision", next.getLong("revision"))
                }
                updateCameraReadout(camera)
            }
            return
        }
        if (BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) snapshotsPublished++
        lastCanvasReady = next.optBoolean("canvas_ready")
        val stage = when { next.optBoolean("shaders_ready") -> 3; next.optBoolean("brush_ready") -> 2; lastCanvasReady -> 1; next.optBoolean("gpu_ready") -> 0; else -> -1 }
        if (stage > lastStartupStage) {
            val now = SystemClock.elapsedRealtimeNanos()
            for (index in (lastStartupStage + 1)..stage) startupTimes[index] = now
            lastStartupStage = stage
            Log.i("CapyStartup", "stage=$stage boot_ns=$now")
        }
        val localization = packet.objectOrNull("bootstrap")
        if (localization != null) bootstrapForOwner = localization
        val state = next.getJSONObject("state")
        val plots = Native.takeScopes(handle)?.let { scopePlots(it, scopePublication).also { scopePublication = it } }
        val epoch = state.getJSONObject("document_file").optLong("epoch")
        if (epoch != documentEpoch) {
            documentEpoch = epoch
            main.post { filterPreviewCache.reset(); lastPenDevice = null; calibrationPenContact = null }
        }
        state.array("requests").objects().forEach { request ->
            val kind = request.getJSONObject("kind")
            when (kind.getString("type")) {
                "save_settings" -> {
                    saved.edit().putString("settings", kind.getJSONObject("settings").toString()).apply()
                    Native.dispatch(handle, obj("type" to "complete_request", "id" to request.getLong("id"), "error" to null).toString())
                }
                "export_keymap", "import_keymap" -> {
                    main.post { keymapFile = kind }
                    Native.dispatch(handle, obj("type" to "complete_request", "id" to request.getLong("id"), "error" to null).toString())
                }
                "workspace" -> onWorkspaceWake()
            }
        }
        if (measuredPublications != null && contentChanged(previousModel, next)) panelContentChanges++
        recordPublication()
        main.post { androidx.compose.runtime.snapshots.Snapshot.withMutableSnapshot {
            vectorSurfaces?.let(::applyPanelVectors)
            plots?.let { scopes = it }
            localization?.let { bootstrap = it }
            packet.objectOrNull("catalog")?.let { catalog = it }
            colorPreview = next.objectOrNull("color_preview")
            commandSearch = state.objectOrNull("command_search")
            (snapshot as? ObservedModel ?: ObservedModel(listOf("layout", "state", "state.workspace", "state.workspace.layout", "state.document_file", "state.layer_tools", "state.brush",
                "state.brush_settings", "state.tool_set", "state.tool_panels.brush_sets", "state.tool_panels.sculpt_sets", "state.tool_panels.tools")).also { snapshot = it }).assign(next)
            publishNotice(state.optJSONObject("notice"))
            publishHostError(state.optString("host_error").takeUnless { state.isNull("host_error") })
            drawingTabs.refresh()
            workspaceContentRevision = next.objectOrNull("workspace_update")?.optLong("content_revision", -1L) ?: -1L
            workspaceModelRevision = geometry?.modelRevision ?: -1L
            if (geometry != null) applyWorkspacePublication(geometry) else {
                workspaceGeometry = null
                workspaceRevision = -1L
            }
            updateCameraReadout(state.getJSONObject("camera"))
        } }
    }
    private fun applyWorkspacePublication(next: WorkspacePublication) {
        if (next.modelRevision != workspaceModelRevision || next.revision < workspaceRevision) return
        workspaceRevision = next.revision
        workspaceGeometry = next.geometry
        applyCanvasBar(next.canvasBar)
        val geometry = next.geometry
        if (geometry.group != null && geometry.bounds != null) lastWorkspaceGroup = geometry.group to geometry.bounds
    }
    private fun contentChanged(previous: JSONObject?, next: JSONObject): Boolean {
        val before = previous?.optJSONObject("state") ?: return true
        val after = next.getJSONObject("state")
        return listOf("panels", "color_panel", "palette_panel").any { previous.opt(it) !== next.opt(it) } ||
            (before.keys().asSequence() + after.keys().asSequence()).distinct()
                .filter { it !in listOf("workspace", "revision", "settings_open", "preferences", "command_search", "canvas_bar") }
                .any { before.opt(it) !== after.opt(it) }
    }
    private fun applyModelUpdate(previous: JSONObject, packet: JSONObject): JSONObject {
        val result = previous.copy()
        val copied = java.util.Collections.newSetFromMap(java.util.IdentityHashMap<Any, Boolean>()).apply { add(result) }
        fun get(container: Any, segment: String): Any? =
            if (container is JSONArray) container.opt(segment.toInt()) else (container as JSONObject).opt(segment)
        fun set(container: Any, segment: String, value: Any?) {
            if (container is JSONArray) container.put(segment.toInt(), value) else (container as JSONObject).put(segment, value)
        }
        fun parent(path: JSONArray): Any {
            var target: Any = result
            for (i in 0 until path.length() - 1) {
                val segment = path.getString(i)
                val child = checkNotNull(get(target, segment))
                target = if (child in copied) child else when (child) {
                    is JSONArray -> JSONArray().also { copy -> for (index in 0 until child.length()) copy.put(child.opt(index)) }
                    else -> (child as JSONObject).copy()
                }.also { copy -> copied.add(copy); set(target, segment, copy) }
            }
            return target
        }
        val changes = packet.getJSONArray("model_update")
        for (i in 0 until changes.length()) {
            val change = changes.getJSONArray(i); val path = change.getJSONArray(0)
            val target = parent(path)
            val name = path.getString(path.length() - 1)
            set(target, name, shareModel(get(target, name), change.get(1)))
        }
        return result
    }
    private fun updateCameraReadout(camera: JSONObject) {
        cameraZoom = camera.number("zoom", 1.0)
        cameraRotation = camera.number("rotation")
        cameraLocks = camera.optBoolean("zoom_locked") to camera.optBoolean("rotation_locked")
        cameraReadout = CameraReadout((cameraZoom * 100).roundToInt(),
            (camera.number("rotation") * 180 / Math.PI).roundToInt())
    }
    override fun onCleared() {
        canvasBarReturn?.let(main::removeCallbacks)
        canvasBarReturn = null
        layerThumbnails.close()
        proof.pause()
        hdr.pause()
        documents.images.cancel()
        documents.clipboard.cancel()
        recovery.close {worker.post {
            disposed = true
            languageWorker.shutdown()
            worker.removeCallbacks(workspaceTick)
            attached = false
            if (handle != 0L) attempt(canvas = false) { updateWorkspaceManager(obj("type" to "close")) }
            // Continue polling storage replies on their exclusive native owner
            // after Activity teardown. Never block the UI or discard an accepted
            // close just because its SQLite reply has not arrived yet.
            val drain = object : Runnable {
                override fun run() {
                    var busy = false
                    if (handle != 0L) runCatching {
                        val result = JSONObject(Native.workspace(handle, obj("type" to "tick").toString()))
                        busy = result.objectOrNull("view")?.optBoolean("busy") == true
                    }
                    if (busy) { worker.postDelayed(this, 20); return }
                    disposed = true
                    if (handle != 0L) { Native.setWake(handle, null); Native.destroy(handle); handle = 0 }
                    thread.quitSafely()
                }
            }
            worker.post(drain)
        }}
    }
}

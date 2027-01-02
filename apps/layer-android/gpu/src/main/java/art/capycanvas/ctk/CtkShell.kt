package art.capycanvas.ctk

import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentCallbacks2
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Region
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.os.ext.SdkExtensions
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.view.AttachedSurfaceControl
import android.view.Display
import android.view.DragEvent
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.MotionPredictor
import android.view.RoundedCorner
import android.view.Surface
import android.view.SurfaceControl
import android.view.SurfaceControlViewHost
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewTreeObserver
import android.view.WindowInsets
import android.view.WindowInsetsAnimation
import android.view.WindowInsetsController
import android.view.WindowManager
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.view.inputmethod.SurroundingText
import android.view.inputmethod.TextAttribute
import android.view.accessibility.AccessibilityManager
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeProvider
import android.widget.FrameLayout
import android.window.BackEvent
import android.window.OnBackAnimationCallback
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import art.capycanvas.gpu.R
import java.io.File
import java.util.TimeZone
import java.util.function.Consumer

object CtkShell {
    private val layerNames = arrayOf("ctk-canvas", "ctk-tooltip")
    private const val OUTER_PARENT_NAME = "ctk-picture-outer"
    private const val INNER_PARENT_NAME = "ctk-picture-inner"
    private const val PICTURE_PARENT_Z = 2
    private const val TOOLTIP_Z = 3
    private const val FLAG_ATTACH_HIERARCHY = 1L
    private const val FLAG_RESIZE_CANVAS = 2L
    private const val APP_TYPE = "ctk.app.type"
    private const val APP_DATA = "ctk.app.data"
    private const val URI_GRANTS = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION

    @Volatile private var pictureOuter: SurfaceControl? = null
    @Volatile private var pictureInner: SurfaceControl? = null
    @Volatile private var layers: Array<SurfaceControl>? = null
    private var canvasHost: SurfaceControlViewHost? = null
    private var canvasSurfacePackage: SurfaceControlViewHost.SurfacePackage? = null
    private var hostedCanvasView: SurfaceView? = null
    @Volatile private var hostedCanvasActive = false
    @Volatile private var hostedDisplayId = -1
    @Volatile private var desiredHdrHeadroom = 1f
    private val hostedResize = HostedCanvasResize()
    private val hdrRatioBinding = HdrRatioBinding<Display, Consumer<Display>>()
    private var rootView: FrameLayout? = null
    @Volatile private var exclusionCoords = IntArray(0)
    private val mainHandler = Handler(Looper.getMainLooper())
    private val adjustmentBounds = MainAdjustmentBoundsStore { host?.syncPanel() }
    private var host: InputView? = null
    private var activity: Activity? = null
    private var onFirstSurface: (() -> Unit)? = null
    private var activities = 0
    private var backCallback: Any? = null
    private var backRegistered = false
    @Volatile private var backEnabled = true
    @Volatile private var statusBarVisible = false
    @Volatile private var statusBarLightIcons = false
    @Volatile private var textInput = TextInput(false, 0, 0, "", 0, 0, -1, -1)

    private class TextInput(
        val enabled: Boolean, val inputType: Int, val imeOptions: Int, val text: String,
        val selStart: Int, val selEnd: Int, val composeStart: Int, val composeEnd: Int,
    )

    private class TextConnection(view: View) : BaseInputConnection(view, false) {
        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            nativeIme(0, text?.toString().orEmpty(), 0, 0)
            return true
        }

        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            nativeIme(1, text?.toString().orEmpty(), 0, 0)
            return true
        }

        @SuppressLint("NewApi")
        override fun replaceText(
            start: Int,
            end: Int,
            text: CharSequence,
            newCursorPosition: Int,
            textAttribute: TextAttribute?,
        ): Boolean {
            val from = minOf(start, end).coerceAtLeast(0)
            val to = maxOf(start, end).coerceAtLeast(from)
            val input = textInput
            if (from < to) {
                val sameComposing = input.composeStart == from && input.composeEnd == to
                if (!sameComposing) {
                    if (input.composeStart >= 0 && input.composeEnd > input.composeStart) {
                        nativeIme(2, "", 0, 0)
                    }
                    nativeIme(4, "", from, to)
                }
            }
            nativeIme(1, text.toString(), 0, 0)
            return true
        }

        override fun finishComposingText(): Boolean {
            nativeIme(2, "", 0, 0)
            return true
        }

        override fun setComposingRegion(start: Int, end: Int): Boolean {
            nativeIme(4, "", start, end)
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            nativeIme(3, "", beforeLength, afterLength)
            return true
        }

        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
            val input = textInput
            val start = input.selStart.coerceIn(0, input.text.length)
            val end = input.selEnd.coerceIn(start, input.text.length)
            var beforeUnits = 0
            var remaining = beforeLength.coerceAtLeast(0)
            var pos = start
            while (remaining > 0 && pos > 0) {
                val len = Character.charCount(Character.codePointBefore(input.text, pos))
                pos -= len
                beforeUnits += len
                remaining--
            }
            var afterUnits = 0
            remaining = afterLength.coerceAtLeast(0)
            pos = end
            while (remaining > 0 && pos < input.text.length) {
                val len = Character.charCount(Character.codePointAt(input.text, pos))
                pos += len
                afterUnits += len
                remaining--
            }
            return deleteSurroundingText(beforeUnits, afterUnits)
        }

        override fun getSurroundingText(beforeLength: Int, afterLength: Int, flags: Int): SurroundingText {
            val input = textInput
            val selStart = input.selStart.coerceIn(0, input.text.length)
            val selEnd = input.selEnd.coerceIn(selStart, input.text.length)
            val from = (selStart - beforeLength.coerceAtLeast(0)).coerceAtLeast(0)
            val to = (selEnd + afterLength.coerceAtLeast(0)).coerceAtMost(input.text.length)
            return SurroundingText(input.text.substring(from, to), selStart - from, selEnd - from, from)
        }

        override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence {
            val input = textInput
            val end = input.selStart.coerceIn(0, input.text.length)
            return input.text.substring((end - n).coerceAtLeast(0), end)
        }

        override fun getTextAfterCursor(n: Int, flags: Int): CharSequence {
            val input = textInput
            val start = input.selEnd.coerceIn(0, input.text.length)
            return input.text.substring(start, (start + n).coerceAtMost(input.text.length))
        }

        override fun getSelectedText(flags: Int): CharSequence? {
            val input = textInput
            val start = input.selStart.coerceIn(0, input.text.length)
            return input.text.substring(start, input.selEnd.coerceIn(start, input.text.length)).ifEmpty { null }
        }
    }

    fun attach(activity: Activity, onFirstSurface: () -> Unit): Int {
        val presence = ++activities
        nativeLifecycle(presence, 0)
        this.activity = activity
        this.onFirstSurface = onFirstSurface
        val view = InputView(activity, presence).apply {
            setZOrderOnTop(true)
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ ->
                applySystemGestureExclusions()
                syncPanel()
            }
        }
        val replaced = host
        unbindRatioListener()
        host = view
        replaced?.syncPanel()
        adjustmentBounds.bind(presence) { mainHandler.post(it) }
        reportTouchSettings(view)
        reportAppearance(view)
        val root = FrameLayout(activity).apply {
            setWillNotDraw(false)
            addView(view, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        }
        rootView = root
        activity.setContentView(root)
        view.requestFocus()
        activity.window.apply {
            @Suppress("DEPRECATION")
            clearFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN)
            attributes = attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                rotationAnimation = rotationAnimationForSdk(Build.VERSION.SDK_INT)
            }
        }
        activity.window.decorView.apply {
            setOnApplyWindowInsetsListener { _, insets ->
                view.onInsetsApplied(insets)
                WindowInsets.CONSUMED
            }
            setWindowInsetsAnimationCallback(object : WindowInsetsAnimation.Callback(WindowInsetsAnimation.Callback.DISPATCH_MODE_STOP) {
                override fun onPrepare(animation: WindowInsetsAnimation) {
                    if (animation.typeMask and WindowInsets.Type.ime() != 0) view.setKeyboardMoving(true)
                }

                override fun onStart(animation: WindowInsetsAnimation, bounds: WindowInsetsAnimation.Bounds): WindowInsetsAnimation.Bounds {
                    if (view.isKeyboardMoving()) rootWindowInsets?.let { view.onImeInsets(it) }
                    return bounds
                }

                override fun onProgress(insets: WindowInsets, running: MutableList<WindowInsetsAnimation>): WindowInsets = insets

                override fun onEnd(animation: WindowInsetsAnimation) {
                    if (animation.typeMask and WindowInsets.Type.ime() == 0) return
                    view.setKeyboardMoving(false)
                    rootWindowInsets?.let { view.onImeInsets(it) }
                }
            })
        }
        applySystemBars(activity)
        activity.registerComponentCallbacks(object : ComponentCallbacks2 {
            override fun onTrimMemory(level: Int) = nativeTrimMemory(level)
            override fun onConfigurationChanged(configuration: Configuration) = Unit
            @Deprecated("Deprecated in Java")
            override fun onLowMemory() = nativeTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
        })
        if (Build.VERSION.SDK_INT >= 33) {
            backRegistered = false
            backCallback = createBackCallback()
            syncBackRegistration(activity)
        }
        return presence
    }

    private fun createBackCallback(): OnBackInvokedCallback =
        if (Build.VERSION.SDK_INT >= 34) {
            object : OnBackAnimationCallback {
                override fun onBackStarted(backEvent: BackEvent) = nativeBackGesture(0, backEvent.progress)
                override fun onBackProgressed(backEvent: BackEvent) = nativeBackGesture(1, backEvent.progress)
                override fun onBackInvoked() = nativeBackGesture(2, 1f)
                override fun onBackCancelled() = nativeBackGesture(3, 0f)
            }
        } else {
            OnBackInvokedCallback { nativeBack() }
        }

    private fun syncBackRegistration(activity: Activity) {
        if (Build.VERSION.SDK_INT < 33) return
        val callback = backCallback as? OnBackInvokedCallback ?: return
        val want = backEnabled
        if (want == backRegistered) return
        if (want) {
            activity.onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback)
        } else {
            activity.onBackInvokedDispatcher.unregisterOnBackInvokedCallback(callback)
        }
        backRegistered = want
    }

    @JvmStatic
    fun setBackEnabled(enabled: Boolean) {
        backEnabled = enabled
        val activity = activity ?: return
        if (Build.VERSION.SDK_INT >= 33) {
            activity.runOnUiThread { syncBackRegistration(activity) }
        }
    }

    @JvmStatic
    fun setAdjustmentBounds(generation: Long, sceneSeq: Long, sampleSeq: Long, coords: IntArray) {
        adjustmentBounds.offer(AdjustmentBounds(generation, sceneSeq, sampleSeq, coords))
    }

    @JvmStatic
    fun setSystemGestureExclusions(coords: IntArray) {
        exclusionCoords = coords
        val activity = activity ?: return
        activity.runOnUiThread {
            applySystemGestureExclusions()
            host?.syncPanel()
        }
    }

    private fun applySystemGestureExclusions() {
        val root = rootView ?: return
        val coords = exclusionCoords
        val rootWidth = root.width
        val rootHeight = root.height
        if (coords.isEmpty() || rootWidth <= 0 || rootHeight <= 0) {
            root.systemGestureExclusionRects = emptyList()
            return
        }
        val rects = ArrayList<android.graphics.Rect>(coords.size / 4)
        var i = 0
        while (i + 3 < coords.size) {
            val left = coords[i].coerceIn(0, rootWidth)
            val top = coords[i + 1].coerceIn(0, rootHeight)
            val right = coords[i + 2].coerceIn(0, rootWidth)
            val bottom = coords[i + 3].coerceIn(0, rootHeight)
            if (right > left && bottom > top) {
                rects.add(android.graphics.Rect(left, top, right, bottom))
            }
            i += 4
        }
        root.systemGestureExclusionRects = rects
    }

    @JvmStatic
    fun moveToBack() {
        activity?.let { it.runOnUiThread { it.moveTaskToBack(true) } }
    }

    @JvmStatic
    fun setStartingWindowDark(dark: Boolean) {
        if (Build.VERSION.SDK_INT < 33) return
        val activity = activity ?: return
        val theme = if (dark) R.style.CapyLaunch_Dark else R.style.CapyLaunch_Light
        activity.runOnUiThread { activity.splashScreen.setSplashScreenTheme(theme) }
    }

    @JvmStatic
    fun setSystemBars(statusVisible: Boolean, lightIcons: Boolean) {
        statusBarVisible = statusVisible
        statusBarLightIcons = lightIcons
        val activity = activity ?: return
        activity.runOnUiThread { applySystemBars(activity) }
    }

    private fun applySystemBars(activity: Activity) {
        activity.window.insetsController?.apply {
            systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            val appearance = if (statusBarLightIcons) 0 else WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
            setSystemBarsAppearance(appearance, WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS)
            if (statusBarVisible) {
                show(WindowInsets.Type.statusBars())
            } else {
                hide(WindowInsets.Type.statusBars())
            }
            hide(WindowInsets.Type.navigationBars())
        }
    }

    private val cornerPositions = intArrayOf(RoundedCorner.POSITION_TOP_LEFT, RoundedCorner.POSITION_TOP_RIGHT,
        RoundedCorner.POSITION_BOTTOM_RIGHT, RoundedCorner.POSITION_BOTTOM_LEFT)

    private fun roundedCorners(activity: Activity, insets: WindowInsets): FloatArray {
        val window = activity.windowManager.currentWindowMetrics.bounds
        val right = window.width()
        val bottom = window.height()
        return FloatArray(cornerPositions.size) { index ->
            val position = cornerPositions[index]
            val corner = insets.getRoundedCorner(position) ?: return@FloatArray 0f
            val leftSide = position == RoundedCorner.POSITION_TOP_LEFT || position == RoundedCorner.POSITION_BOTTOM_LEFT
            val topSide = position == RoundedCorner.POSITION_TOP_LEFT || position == RoundedCorner.POSITION_TOP_RIGHT
            val x = if (leftSide) corner.center.x else right - corner.center.x
            val y = if (topSide) corner.center.y else bottom - corner.center.y
            if (x in 0..corner.radius && y in 0..corner.radius) corner.radius.toFloat() else 0f
        }
    }

    fun focusChanged(activity: Activity, presence: Int, focused: Boolean) {
        if (focused) applySystemBars(activity)
        nativeFocusChanged(presence, focused)
    }

    fun back() = nativeBack()

    private class InputView(context: Context, val presence: Int) : SurfaceView(context), SurfaceHolder.Callback {
        private var surfaceRotation = -1
        private var keyboardMoving = false
        private var appliedInsets: WindowInsets? = null
        private val screenOrigin = IntArray(2)
        private val rootOrigin = IntArray(2)
        private val sampleInts = IntArray(10)
        private val sampleFloats = FloatArray(26)
        private val preDrawListener = ViewTreeObserver.OnPreDrawListener {
            sampleAndPlace()
            syncPanel()
            true
        }
        private var predictor: MotionPredictor? = null
        private var predictorDevice: Int? = null
        private var externalDrag = false
        val controlPanel = ControlPanel<PanelView>(
            postAtFront = { mainHandler.postAtFrontOfQueue(it) },
            cancelPost = { mainHandler.removeCallbacks(it) },
            flush = { discard -> nativeFlushMotion(presence, discard) },
            add = { PanelView(this).apply { addWindow() } },
            remove = { it.removeWindow() },
        )
        private var accent = 0
        private val accessibilityManager = context.getSystemService(AccessibilityManager::class.java)
        private val touchExplorationListener = AccessibilityManager.TouchExplorationStateChangeListener { exploring ->
            if (isAttachedToWindow) {
                controlPanel.explore(exploring)
                syncPanel()
            }
        }
        private val accessibilityNodes = object : AccessibilityNodeProvider() {
            override fun createAccessibilityNodeInfo(virtualViewId: Int): AccessibilityNodeInfo? =
                nativeAccessibilityNode(this@InputView, virtualViewId)
                    ?: if (virtualViewId == AccessibilityNodeProvider.HOST_VIEW_ID) AccessibilityNodeInfo(this@InputView).also { onInitializeAccessibilityNodeInfo(it) } else null

            override fun findFocus(focus: Int): AccessibilityNodeInfo? = nativeAccessibilityFocus(this@InputView, focus)

            override fun performAction(virtualViewId: Int, action: Int, arguments: Bundle?): Boolean =
                nativeAccessibilityAction(this@InputView, virtualViewId, action, arguments)
        }

        override fun getAccessibilityNodeProvider(): AccessibilityNodeProvider = accessibilityNodes

        init {
            isFocusable = true
            isFocusableInTouchMode = true
            holder.addCallback(this)
        }

        fun setKeyboardMoving(moving: Boolean) {
            keyboardMoving = moving
        }

        fun isKeyboardMoving(): Boolean = keyboardMoving

        fun onInsetsApplied(insets: WindowInsets) {
            if (!keyboardMoving) {
                appliedInsets = insets
            }
        }

        fun onImeInsets(insets: WindowInsets) {
            appliedInsets = insets
            rootView?.invalidate()
        }

        override fun onAttachedToWindow() {
            super.onAttachedToWindow()
            viewTreeObserver.addOnPreDrawListener(preDrawListener)
            if (controlPanelSupported(Build.VERSION.SDK_INT)) {
                accessibilityManager.addTouchExplorationStateChangeListener(touchExplorationListener)
                controlPanel.explore(accessibilityManager.isTouchExplorationEnabled)
            }
        }

        override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
            super.onWindowFocusChanged(hasWindowFocus)
            syncPanel()
        }

        override fun onDetachedFromWindow() {
            if (viewTreeObserver.isAlive) {
                viewTreeObserver.removeOnPreDrawListener(preDrawListener)
            }
            accessibilityManager.removeTouchExplorationStateChangeListener(touchExplorationListener)
            controlPanel.retire()
            unbindRatioListener(presence)
            nativeRevoke(presence, false)
            adjustmentBounds.clear(presence)
            super.onDetachedFromWindow()
        }

        override fun surfaceCreated(holder: SurfaceHolder) {
            if (pictureOuter == null) {
                pictureOuter = SurfaceControl.Builder().setName(OUTER_PARENT_NAME).build()
            }
            if (pictureInner == null) {
                pictureInner = SurfaceControl.Builder().setName(INNER_PARENT_NAME).build()
            }
            if (layers == null && canvasHost == null && !hostCanvas(this)) {
                val created = Array(layerNames.size) { index ->
                    SurfaceControl.Builder().setName(layerNames[index]).setBufferSize(1, 1).setOpaque(index == 0).build()
                }
                layers = created
                reportDisplay(this)
                nativeAttach(Array(created.size) { Surface(created[it]) })
                reportTouchSettings(this)
                reportAppearance(this)
                activity?.window?.decorView?.requestApplyInsets()
            }
            nativeRevoke(presence, false)
            adjustmentBounds.clear(presence)
        }

        override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
            val display = if (width > 0 && height > 0) this.display else null
            surfaceRotation = display?.rotation ?: -1
            sampleInts[0] = display?.displayId ?: -1
            if (host === this) reportDisplay(this)
            reportTouchSettings(this)
            reportAppearance(this)
            rootView?.invalidate()
        }

        override fun surfaceDestroyed(holder: SurfaceHolder) {
            surfaceRotation = -1
            sampleInts[0] = -1
            unbindRatioListener(presence)
            val current = nativeRevoke(presence, true)
            adjustmentBounds.clear(presence)
            if (current) {
                SurfaceControl.Transaction().apply {
                    pictureOuter?.let { reparent(it, null) }
                    layers?.getOrNull(1)?.let {
                        setVisibility(it, false)
                        reparent(it, null)
                    }
                }.apply()
            }
        }

        private fun sampleAndPlace() {
            val display = this.display
            if (surfaceRotation < 0 || !isAttachedToWindow || display == null) {
                nativeRevoke(presence, false)
                adjustmentBounds.clear(presence)
                return
            }
            surfaceRotation = resolvedSurfaceRotation(surfaceRotation, sampleInts[0], display.displayId, display.rotation)
            val maxBounds = context.getSystemService(WindowManager::class.java)?.maximumWindowMetrics?.bounds
            val maxW = maxBounds?.width() ?: 0
            val maxH = maxBounds?.height() ?: 0
            getLocationOnScreen(screenOrigin)
            getLocationInSurface(rootOrigin)
            val metrics = resources.displayMetrics
            val insets = if (keyboardMoving) appliedInsets ?: rootView?.rootWindowInsets else rootView?.rootWindowInsets ?: appliedInsets

            sampleInts[0] = display.displayId
            sampleInts[1] = surfaceRotation
            sampleInts[2] = width
            sampleInts[3] = height
            sampleInts[4] = maxW
            sampleInts[5] = maxH
            sampleInts[6] = screenOrigin[0]
            sampleInts[7] = screenOrigin[1]
            sampleInts[8] = rootOrigin[0]
            sampleInts[9] = rootOrigin[1]

            sampleFloats[0] = metrics.density
            sampleFloats[1] = metrics.xdpi
            sampleFloats[2] = metrics.ydpi
            sampleFloats[3] = display.refreshRate
            if (insets != null) {
                val safe = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                val cutout = insets.getInsets(WindowInsets.Type.displayCutout())
                val systemBars = insets.getInsets(WindowInsets.Type.systemBars())
                val keyboard = insets.getInsets(WindowInsets.Type.ime()).bottom.coerceAtLeast(0)
                val corners = (context as? Activity)?.let { roundedCorners(it, insets) } ?: FloatArray(4)
                val gestures = insets.getInsets(WindowInsets.Type.systemGestures())
                val statusBarTop = insets.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars()).top
                sampleFloats[4] = safe.top.toFloat()
                sampleFloats[5] = safe.right.toFloat()
                sampleFloats[6] = safe.bottom.toFloat()
                sampleFloats[7] = safe.left.toFloat()
                sampleFloats[8] = cutout.top.toFloat()
                sampleFloats[9] = cutout.right.toFloat()
                sampleFloats[10] = cutout.bottom.toFloat()
                sampleFloats[11] = cutout.left.toFloat()
                sampleFloats[12] = systemBars.top.toFloat()
                sampleFloats[13] = systemBars.right.toFloat()
                sampleFloats[14] = systemBars.bottom.toFloat()
                sampleFloats[15] = systemBars.left.toFloat()
                sampleFloats[16] = keyboard.toFloat()
                sampleFloats[17] = corners[0]
                sampleFloats[18] = corners[1]
                sampleFloats[19] = corners[2]
                sampleFloats[20] = corners[3]
                sampleFloats[21] = gestures.top.toFloat()
                sampleFloats[22] = gestures.right.toFloat()
                sampleFloats[23] = gestures.bottom.toFloat()
                sampleFloats[24] = gestures.left.toFloat()
                sampleFloats[25] = statusBarTop.toFloat()
            } else {
                sampleFloats.fill(0f, 4, 26)
            }
            val barsVisible = insets != null &&
                (insets.isVisible(WindowInsets.Type.navigationBars()) || insets.isVisible(WindowInsets.Type.ime()))

            val sampled = nativeSample(presence, sampleInts, sampleFloats, barsVisible) ?: return
            if (sampled.size == 1) {
                adjustmentBounds.publish(presence, sampled[0])
                return
            }
            adjustmentBounds.clear(presence)
            val applied = applyTwoParentTransaction(sampled)
            if (nativeCommitPlacement(presence, sampled[0], applied)) {
                adjustmentBounds.publish(presence, sampled[0])
                onFirstSurface?.also { onFirstSurface = null }?.invoke()
            }
        }

        private fun applyTwoParentTransaction(cmd: LongArray): Boolean {
            val outer = pictureOuter ?: return false
            val inner = pictureInner ?: return false
            val created = layers ?: return false
            val root = rootSurfaceControl ?: return false
            val flags = cmd[1]
            val natW = cmd[2].toInt()
            val natH = cmd[3].toInt()
            if (hostedCanvasActive) {
                val step = hostedResize.preparePlacement(natW, natH)
                if (step.relayout) relayoutHostedCanvas(natW.coerceAtLeast(1), natH.coerceAtLeast(1))
                if (!step.ready) {
                    if (step.retryInvalidate) mainHandler.post { host?.invalidate(); rootView?.invalidate() }
                    return false
                }
            } else if ((flags and FLAG_RESIZE_CANVAS) != 0L) {
                SurfaceControl.Transaction().use {
                    it.setBufferSize(created[0], natW.coerceAtLeast(1), natH.coerceAtLeast(1))
                    it.apply()
                }
            }
            val tx = if ((flags and FLAG_ATTACH_HIERARCHY) != 0L) {
                val base = root.buildReparentTransaction(outer) ?: return false
                val tipTx = root.buildReparentTransaction(created[1]) ?: run {
                    base.close()
                    return false
                }
                base.merge(tipTx)
                tipTx.close()
                base.setLayer(outer, PICTURE_PARENT_Z)
                base.setVisibility(outer, true)
                base.reparent(inner, outer)
                base.setLayer(inner, 0)
                base.setVisibility(inner, true)
                base.reparent(created[0], inner)
                base.setLayer(created[0], 0)
                base.setVisibility(created[0], true)
                base.setLayer(created[1], TOOLTIP_Z)
                base
            } else {
                SurfaceControl.Transaction()
            }
            tx.setVisibility(created[1], false)
            @Suppress("DEPRECATION")
            tx.setGeometry(inner, Rect(0, 0, natW, natH), Rect(cmd[5].toInt(), cmd[6].toInt(), cmd[7].toInt(), cmd[8].toInt()), cmd[4].toInt())
            @Suppress("DEPRECATION")
            tx.setGeometry(outer, Rect(0, 0, width, height), Rect(cmd[10].toInt(), cmd[11].toInt(), cmd[12].toInt(), cmd[13].toInt()), cmd[9].toInt())
            val applied = root.applyTransactionOnDraw(tx)
            if (applied) {
                rootView?.invalidate()
                invalidate()
            } else {
                tx.close()
            }
            return applied
        }

        override fun onCheckIsTextEditor(): Boolean = textInput.enabled

        override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
            val input = textInput
            if (!input.enabled) return null
            outAttrs.inputType = input.inputType
            outAttrs.imeOptions = input.imeOptions
            outAttrs.initialSelStart = input.selStart
            outAttrs.initialSelEnd = input.selEnd
            outAttrs.setInitialSurroundingText(input.text)
            return TextConnection(this)
        }

        override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean =
            isHistoryShortcutWhileTyping(textInput.enabled, keyCode, event.metaState) && key(event, event.action == KeyEvent.ACTION_DOWN) || super.onKeyPreIme(keyCode, event)

        override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = key(event, true) || super.onKeyDown(keyCode, event)

        override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean = key(event, false) || super.onKeyUp(keyCode, event)

        private fun key(event: KeyEvent, down: Boolean): Boolean {
            val shortcutMeta = KeyEvent.META_CTRL_MASK or KeyEvent.META_META_MASK
            val textMeta = event.metaState and shortcutMeta.inv()
            val typed = event.getUnicodeChar(textMeta)
            val base = if (typed == 0 && event.metaState and shortcutMeta != 0) event.getUnicodeChar(textMeta and KeyEvent.META_ALT_MASK.inv()) else typed
            if (base and KeyCharacterMap.COMBINING_ACCENT != 0) {
                if (down) accent = base and KeyCharacterMap.COMBINING_ACCENT_MASK
                return true
            }
            val composed = if (down && accent != 0 && base != 0) KeyCharacterMap.getDeadChar(accent, base) else 0
            if (down && base != 0) accent = 0
            val unicode = if (composed != 0) composed else base
            return nativeKey(event.keyCode, unicode, event.metaState, down, event.repeatCount)
        }

        override fun onTouchEvent(event: MotionEvent): Boolean = deliverMotion(this, event, true, 0f, 0f)

        override fun onHoverEvent(event: MotionEvent): Boolean {
            if (accessibilityManager.isTouchExplorationEnabled && nativeAccessibilityHover(this, event.action, event.x, event.y)) return true
            return deliverMotion(this, event, false, 0f, 0f)
        }

        override fun onGenericMotionEvent(event: MotionEvent): Boolean = deliverMotion(this, event, false, 0f, 0f)

        fun deliverMotion(receiver: View, event: MotionEvent, touch: Boolean, offsetX: Float, offsetY: Float): Boolean {
            if (touch && event.actionMasked == MotionEvent.ACTION_DOWN) receiver.requestUnbufferedDispatch(event)
            val joinedPresence = if (controlPanel.join.attached) presence else 0
            val fromPanel = receiver !== this
            val translated = if (fromPanel) MotionEvent.obtain(event).apply { offsetLocation(offsetX, offsetY) } else null
            try {
                val delivered = translated ?: event
                val rotation = display?.rotation ?: -1
                val predictor = if (touch) predictorFor(delivered) else null
                nativeMotion(joinedPresence, fromPanel, delivered, delivered.classification, false, predictor != null, rotation)
                if (joinedPresence != 0) controlPanel.join.motionJoined()
                if (predictor != null) predict(predictor, joinedPresence, fromPanel, delivered, rotation)
            } finally {
                translated?.recycle()
            }
            return true
        }

        override fun onDragEvent(event: DragEvent): Boolean {
            val description = event.clipDescription
            val types = Array(description?.mimeTypeCount ?: 0) { description!!.getMimeType(it) }
            val wanted = nativeDrag(event.action, event.x, event.y, types)
            if (event.action == DragEvent.ACTION_DRAG_STARTED) externalDrag = wanted
            if (event.action == DragEvent.ACTION_DRAG_ENDED) externalDrag = false
            syncPanel()
            if (event.action != DragEvent.ACTION_DROP || !wanted) return wanted
            val activity = context as? Activity ?: return false
            activity.requestDragAndDropPermissions(event) ?: return false
            val clip = event.clipData ?: return false
            val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
            val (x, y) = event.x to event.y
            background("ctk-drop-read") { nativeDropped(x, y, uriStrings(uris), displayNames(activity, uris)) }
            return true
        }

        fun syncPanel() {
            val panel = controlPanel.panel ?: return
            val eligible = host === this && controlPanel.accepting && hasWindowFocus() && !externalDrag
            controlPanel.attempt { panel.project(if (eligible) adjustmentBounds.currentBounds() else null) }
        }

        private fun predictorFor(event: MotionEvent): MotionPredictor? {
            if (Build.VERSION.SDK_INT < 34 || !event.isFromSource(InputDevice.SOURCE_STYLUS) || !hasOnlyPens(event)) return null
            if (event.actionMasked == MotionEvent.ACTION_DOWN && predictorDevice != event.deviceId) {
                predictor = MotionPredictor(context).takeIf { it.isPredictionAvailable(event.deviceId, event.source) }
                predictorDevice = event.deviceId
            }
            return predictor
        }

        private fun hasOnlyPens(event: MotionEvent): Boolean = (0 until event.pointerCount).all {
            event.getToolType(it) == MotionEvent.TOOL_TYPE_STYLUS || event.getToolType(it) == MotionEvent.TOOL_TYPE_ERASER
        }

        private fun predict(predictor: MotionPredictor, joinedPresence: Int, fromPanel: Boolean, event: MotionEvent, rotation: Int) {
            try {
                predictor.record(event)
                if (event.actionMasked != MotionEvent.ACTION_MOVE) return
                val target = System.nanoTime() + (1_000_000_000 / (display?.refreshRate ?: 60f)).toLong()
                predictor.predict(target)?.let { predicted ->
                    try { nativeMotion(joinedPresence, fromPanel, predicted, predicted.classification, true, true, rotation) } finally { predicted.recycle() }
                }
            } catch (_: IllegalArgumentException) {
                this.predictor = null
                predictorDevice = null
            }
        }
    }

    @SuppressLint("NewApi", "ViewConstructor")
    private class PanelView(private val owner: InputView) : View(owner.context) {
        private val windowManager = context.getSystemService(WindowManager::class.java)
        private val visibleRect = Rect()
        private val placement = PanelPlacement()
        private val projection = PanelProjection<AttachedSurfaceControl>(
            applyRegion = { surface, coords -> surface.setTouchableRegion(regionOf(coords)) },
            applyExclusions = { coords -> systemGestureExclusionRects = rectsOf(coords) },
        )

        init {
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            setWillNotDraw(true)
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> owner.syncPanel() }
            viewTreeObserver.addOnPreDrawListener {
                if (projection.applied) owner.controlPanel.open(this) { acceptTouches() }
                owner.syncPanel()
                true
            }
        }

        fun addWindow() {
            val params = WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_APPLICATION_PANEL, PANEL_FLAGS or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE, PixelFormat.TRANSLUCENT,
            ).apply {
                token = owner.windowToken
                gravity = Gravity.TOP or Gravity.START
                title = "CapyControls"
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                fitInsetsTypes = 0
                isFitInsetsIgnoringVisibility = true
            }
            (context as Activity).window.addFlags(WindowManager.LayoutParams.FLAG_SPLIT_TOUCH)
            windowManager.addView(this, params)
        }

        private fun acceptTouches() {
            val params = layoutParams as WindowManager.LayoutParams
            params.flags = params.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE.inv()
            windowManager.updateViewLayout(this, params)
        }

        fun removeWindow() = windowManager.removeViewImmediate(this)

        fun project(bounds: AdjustmentBounds?) {
            val surface = rootSurfaceControl ?: return
            projection.update(surface, bounds?.takeIf { measurePlacement() }, exclusionCoords, placement)
        }

        private fun measurePlacement(): Boolean {
            owner.getLocationOnScreen(placement.mainOrigin)
            getLocationOnScreen(placement.panelOrigin)
            getLocationInSurface(placement.panelInSurface)
            return measureVisible(owner, placement.mainVisible) && measureVisible(this, placement.panelVisible)
        }

        private fun measureVisible(view: View, edges: IntArray): Boolean {
            if (!view.isShown || !view.getLocalVisibleRect(visibleRect)) return false
            edges[0] = visibleRect.left
            edges[1] = visibleRect.top
            edges[2] = visibleRect.right
            edges[3] = visibleRect.bottom
            return true
        }

        override fun onTouchEvent(event: MotionEvent): Boolean = forward(event, true)
        override fun onHoverEvent(event: MotionEvent): Boolean = forward(event, false)
        override fun onGenericMotionEvent(event: MotionEvent): Boolean = forward(event, false)

        private fun forward(event: MotionEvent, touch: Boolean): Boolean {
            getLocationOnScreen(placement.panelOrigin)
            owner.getLocationOnScreen(placement.mainOrigin)
            val (offsetX, offsetY) = panelMotionOffset(placement.panelOrigin, placement.mainOrigin)
            return owner.controlPanel.receive(this, event.deviceId, event.actionMasked, event.buttonState) {
                owner.deliverMotion(this, event, touch, offsetX, offsetY)
            }
        }
    }

    @JvmStatic
    fun placeTooltip(x: Int, y: Int, width: Int, height: Int, visible: Boolean) {
        val control = layers?.getOrNull(1) ?: return
        SurfaceControl.Transaction().apply {
            if (visible) {
                setBufferSize(control, width, height)
                setPosition(control, x.toFloat(), y.toFloat())
            }
            setVisibility(control, visible)
        }.apply()
    }

    @JvmStatic
    fun setTextInput(
        enabled: Boolean, inputType: Int, imeOptions: Int, text: String,
        selStart: Int, selEnd: Int, composeStart: Int, composeEnd: Int, showKeyboard: Boolean, hideKeyboard: Boolean, reset: Boolean,
    ) {
        val view = host ?: return
        view.post {
            val previous = textInput
            textInput = TextInput(enabled, inputType, imeOptions, text, selStart, selEnd, composeStart, composeEnd)
            val methods = view.context.getSystemService(InputMethodManager::class.java) ?: return@post
            when {
                enabled != previous.enabled || inputType != previous.inputType || imeOptions != previous.imeOptions || (enabled && reset) -> {
                    if (enabled) view.requestFocus()
                    methods.restartInput(view)
                }
                enabled -> methods.updateSelection(view, selStart, selEnd, composeStart, composeEnd)
            }
            if (showKeyboard) methods.showSoftInput(view, 0)
            if (hideKeyboard) methods.hideSoftInputFromWindow(view.windowToken, 0)
        }
    }

    @JvmStatic
    fun openContent(uri: String, mode: String): Int = try {
        activity?.contentResolver?.openFileDescriptor(Uri.parse(uri), mode)?.detachFd() ?: -1
    } catch (_: java.io.FileNotFoundException) {
        -2
    } catch (_: Exception) {
        -1
    }

    @JvmStatic
    fun canWriteContent(uri: String): Boolean =
        activity?.checkCallingOrSelfUriPermission(Uri.parse(uri), Intent.FLAG_GRANT_WRITE_URI_PERMISSION) == PackageManager.PERMISSION_GRANTED

    fun openIntent(activity: Activity, intent: Intent?) {
        val uris = when (intent?.action) {
            Intent.ACTION_VIEW -> listOfNotNull(intent.data)
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> intent.clipData?.let { clip -> (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } }.orEmpty().ifEmpty { streamUris(intent) }
            else -> emptyList()
        }.filter { it.scheme == ContentResolver.SCHEME_CONTENT }
        if (uris.isEmpty()) return
        val grant = if (intent!!.flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION != 0) intent.flags and URI_GRANTS else 0
        background("ctk-open-read") {
            if (grant != 0) uris.forEach { runCatching { activity.contentResolver.takePersistableUriPermission(it, grant) } }
            nativeOpened(uriStrings(uris), displayNames(activity, uris))
        }
    }

    @Suppress("DEPRECATION")
    private fun streamUris(intent: Intent): List<Uri> =
        if (intent.action == Intent.ACTION_SEND_MULTIPLE) intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty().filterNotNull()
        else listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM))

    fun activityResult(activity: Activity, requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        val chooser = chooserOf(requestCode) ?: return false
        val uris = data?.takeIf { resultCode == Activity.RESULT_OK }?.let { result ->
            result.clipData?.let { clip -> (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } } ?: listOfNotNull(result.data)
        }
        val grant = (data?.flags ?: 0) and URI_GRANTS
        background("ctk-chooser-read") {
            if (uris == null) return@background nativeChosen(chooser.id, chooser.opens, null, null, null)
            uris.forEach { runCatching { activity.contentResolver.takePersistableUriPermission(it, grant) } }
            nativeChosen(chooser.id, chooser.opens, uriStrings(uris), displayNames(activity, uris), datesTaken(activity, uris))
        }
        return true
    }

    fun configurationChanged(config: Configuration) {
        nativeLocalesChanged()
        host?.let {
            reportDisplay(it)
            (it as? InputView)?.let { view ->
                reportTouchSettings(view)
                reportAppearance(view, config)
            }
        }
    }

    private fun reportAppearance(view: InputView, config: Configuration = view.resources.configuration) {
        nativeAppearance(view.presence, config.uiMode)
    }

    private fun reportTouchSettings(view: InputView) {
        val config = ViewConfiguration.get(view.context)
        val density = view.resources.displayMetrics.density
        nativeTouchSettings(
            view.presence,
            config.scaledTouchSlop.toFloat(),
            density,
            ViewConfiguration.getLongPressTimeout(),
            ViewConfiguration.getDoubleTapTimeout(),
        )
    }

    @SuppressLint("NewApi")
    private fun hostCanvas(view: InputView): Boolean {
        if (Build.VERSION.SDK_INT < 35) return false
        val display = view.display ?: return false
        val token = view.rootSurfaceControl?.inputTransferToken ?: return false
        @Suppress("DEPRECATION")
        val hdrTypes = display.hdrCapabilities?.supportedHdrTypes ?: IntArray(0)
        val ratioAvailable = display.isHdrSdrRatioAvailable
        val highestRatio = if (Build.VERSION.SDK_INT >= 36 && ratioAvailable) display.highestHdrSdrRatio else 0f
        if (!shouldHostHdrCanvas(Build.VERSION.SDK_INT, hdrTypes, ratioAvailable, highestRatio)) return false
        var hosted: SurfaceControlViewHost? = null
        return try {
            val canvasContext = view.context.applicationContext.createDisplayContext(display)
            val canvas = SurfaceView(canvasContext).apply {
                setZOrderOnTop(true)
                setSurfaceLifecycle(SurfaceView.SURFACE_LIFECYCLE_FOLLOWS_ATTACHMENT)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                setDesiredHdrHeadroom(1f)
            }
            val displayId = display.displayId
            val createdHost = SurfaceControlViewHost(canvasContext, display, token).also { hosted = it }
            canvas.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(created: SurfaceHolder) {
                    canvas.rootSurfaceControl?.setTouchableRegion(Region())
                    if (layers == null) {
                        val pkg = createdHost.surfacePackage ?: return
                        canvasSurfacePackage = pkg
                        val tooltip = SurfaceControl.Builder().setName(layerNames[1]).setBufferSize(1, 1).build()
                        layers = arrayOf(pkg.surfaceControl, tooltip)
                        hostedDisplayId = displayId
                        hostedCanvasActive = true
                        host?.let { reportDisplay(it) }
                        nativeAttach(arrayOf(created.surface, Surface(tooltip)))
                        host?.let { current ->
                            reportTouchSettings(current); reportAppearance(current)
                            nativeRevoke(current.presence, false); current.invalidate()
                        }
                        rootView?.invalidate()
                        activity?.window?.decorView?.requestApplyInsets()
                    } else {
                        hostedResize.onSurfaceLost()
                        canvas.setDesiredHdrHeadroom(desiredHdrHeadroom)
                        nativeReplaceCanvasSurface(created.surface)
                        host?.invalidate(); rootView?.invalidate()
                    }
                }

                override fun surfaceChanged(created: SurfaceHolder, format: Int, width: Int, height: Int) {
                    if (!hostedResize.onSurfaceChanged(width, height)) nativeRevokeCanvas(false)
                    host?.invalidate(); rootView?.invalidate()
                }

                override fun surfaceDestroyed(created: SurfaceHolder) {
                    hostedResize.onSurfaceLost()
                    nativeRevokeCanvas(true)
                }
            })
            val initW = display.mode.physicalWidth.coerceAtLeast(1)
            val initH = display.mode.physicalHeight.coerceAtLeast(1)
            hostedResize.onInitialRequest(initW, initH)
            if (Build.VERSION.SDK_INT >= 37) createdHost.setView(canvas, SurfaceControlViewHost.LayoutParams(initW, initH, false))
            else createdHost.setView(canvas, initW, initH)
            canvasHost = createdHost; hostedCanvasView = canvas; hostedDisplayId = displayId
            true
        } catch (_: Throwable) {
            runCatching { hosted?.release() }
            canvasHost = null; canvasSurfacePackage = null; hostedCanvasView = null
            hostedCanvasActive = false; hostedDisplayId = -1
            false
        }
    }

    @SuppressLint("NewApi")
    private fun relayoutHostedCanvas(width: Int, height: Int) {
        val hosted = canvasHost ?: return
        if (Build.VERSION.SDK_INT >= 37) hosted.relayout(SurfaceControlViewHost.LayoutParams(width, height, false))
        else hosted.relayout(width, height)
    }

    @JvmStatic
    @SuppressLint("NewApi")
    fun setDesiredHdrHeadroom(headroom: Float) {
        if (Build.VERSION.SDK_INT < 35) return
        desiredHdrHeadroom = if (headroom.isFinite() && headroom > 1f) headroom else 1f
        mainHandler.post { hostedCanvasView?.setDesiredHdrHeadroom(desiredHdrHeadroom) }
    }

    @SuppressLint("NewApi")
    private fun unbindRatioListener(presence: Int? = null) {
        val unregister: (Display, Consumer<Display>) -> Unit = { d, l ->
            if (Build.VERSION.SDK_INT >= 35) d.unregisterHdrSdrRatioChangedListener(l)
        }
        if (presence == null) hdrRatioBinding.unbind(unregister) else hdrRatioBinding.unbindIfPresence(presence, unregister)
    }

    @SuppressLint("NewApi")
    private fun reportDisplay(view: InputView) {
        val display = view.display
        val wideGamut = view.resources.configuration.isScreenWideColorGamut
        if (display == null) {
            unbindRatioListener(view.presence)
            nativeDisplay(Build.VERSION.SDK_INT, wideGamut, IntArray(0), false, 1f, 0f, -1, hostedCanvasActive, hostedDisplayId)
            return
        }
        @Suppress("DEPRECATION")
        val hdrTypes = display.hdrCapabilities?.supportedHdrTypes ?: IntArray(0)
        val ratioAvailable = Build.VERSION.SDK_INT >= 35 && display.isHdrSdrRatioAvailable
        if (ratioAvailable) {
            val executor = view.context.mainExecutor
            hdrRatioBinding.bind(
                view.presence, display.displayId, display,
                register = { d, cb -> Consumer<Display> { cb(it) }.also { d.registerHdrSdrRatioChangedListener(executor, it) } },
                unregister = { d, l -> d.unregisterHdrSdrRatioChangedListener(l) },
                onChanged = { p, d -> host?.takeIf { it.presence == p && it.display?.displayId == d }?.let { reportDisplay(it) } },
            )
        } else {
            unbindRatioListener(view.presence)
        }
        val ratio = if (ratioAvailable) display.hdrSdrRatio else 1f
        val highestRatio = if (Build.VERSION.SDK_INT >= 36 && ratioAvailable) display.highestHdrSdrRatio else 0f
        nativeDisplay(Build.VERSION.SDK_INT, wideGamut, hdrTypes, ratioAvailable, ratio, highestRatio, display.displayId, hostedCanvasActive, hostedDisplayId)
    }

    fun started(presence: Int) = nativeLifecycle(presence, 1)
    fun resumed(presence: Int) {
        nativeLifecycle(presence, 2)
        host?.takeIf { it.presence == presence }?.let { view ->
            reportDisplay(view)
            reportTouchSettings(view)
            reportAppearance(view)
        }
    }
    fun paused(presence: Int) = nativeLifecycle(presence, 3)
    fun stopped(presence: Int) = nativeLifecycle(presence, 4)

    @JvmStatic
    fun releaseFolderPermission(uriString: String) {
        val activity = activity ?: return
        background("ctk-folder-release") {
            val uri = Uri.parse(uriString)
            runCatching { activity.contentResolver.releasePersistableUriPermission(uri, URI_GRANTS) }
            CtkGalleryStorage.stopLoadingWatch(uri)
        }
    }

    @JvmStatic
    fun chooseFiles(id: Int, save: Boolean, folder: Boolean, multiple: Boolean, name: String, mimeTypes: Array<String>, initialUri: String?) {
        val activity = activity ?: return background("ctk-chooser-read") { nativeChosen(id, false, null, null, null) }
        val opens = !save && !folder
        val intent = if (folder) {
            Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                addFlags(URI_GRANTS or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or Intent.FLAG_GRANT_PREFIX_URI_PERMISSION)
                initialUri?.let { putExtra(DocumentsContract.EXTRA_INITIAL_URI, Uri.parse(it)) }
            }
        } else {
            Intent(if (save) Intent.ACTION_CREATE_DOCUMENT else Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = if (save || mimeTypes.size == 1) mimeTypes.first() else "*/*"
                if (save) putExtra(Intent.EXTRA_TITLE, name)
                else {
                    if (mimeTypes.size > 1) putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes)
                    putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple)
                }
                initialUri?.let { putExtra(DocumentsContract.EXTRA_INITIAL_URI, Uri.parse(it)) }
            }
        }
        activity.runOnUiThread {
            try { activity.startActivityForResult(intent, chooserRequest(Chooser(id, opens))) }
            catch (_: ActivityNotFoundException) { background("ctk-chooser-read") { nativeChosen(id, opens, null, null, null) } }
        }
    }

    @JvmStatic
    fun choosePhotos(id: Int) {
        val activity = activity ?: return background("ctk-chooser-read") { nativeChosen(id, true, null, null, null) }
        activity.runOnUiThread {
            try { activity.startActivityForResult(photoPickerIntent(), chooserRequest(Chooser(id, true))) }
            catch (_: ActivityNotFoundException) { background("ctk-chooser-read") { nativeChosen(id, true, null, null, null) } }
        }
    }

    @SuppressLint("NewApi")
    private fun photoPickerIntent(): Intent =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU || SdkExtensions.getExtensionVersion(Build.VERSION_CODES.R) >= 2) {
            Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*").putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MediaStore.getPickImagesMaxLimit())
        } else {
            Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("image/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }

    @JvmStatic
    fun galleryHasSafTree(treeUri: String): Boolean =
        activity?.let { CtkGalleryStorage.hasSafTree(it, treeUri) } ?: false

    @JvmStatic
    fun galleryList(folderName: String, treeUri: String?): Array<String> =
        activity?.let { CtkGalleryStorage.list(it, folderName, treeUri) }
            ?: arrayOf("E:UNREACHABLE:Activity unavailable")

    @JvmStatic
    fun galleryWriteFromFile(folderName: String, treeUri: String?, relPath: String, tempPath: String, noReplace: Boolean): String =
        activity?.let {
            CtkGalleryStorage.writeFromFile(it, folderName, treeUri, relPath, tempPath, noReplace)
        } ?: "E:UNREACHABLE:Activity unavailable"

    @JvmStatic
    fun galleryRename(folderName: String, treeUri: String?, fromRel: String, toRel: String, noReplace: Boolean): String =
        activity?.let { CtkGalleryStorage.rename(it, folderName, treeUri, fromRel, toRel, noReplace) }
            ?: "E:UNREACHABLE:Activity unavailable"

    @JvmStatic
    fun galleryRemove(folderName: String, treeUri: String?, relPath: String, recursive: Boolean): String =
        activity?.let { CtkGalleryStorage.remove(it, folderName, treeUri, relPath, recursive) }
            ?: "E:UNREACHABLE:Activity unavailable"

    @JvmStatic
    fun galleryMkdir(folderName: String, treeUri: String?, relPath: String): String =
        activity?.let { CtkGalleryStorage.mkdir(it, folderName, treeUri, relPath) }
            ?: "E:UNREACHABLE:Activity unavailable"

    @JvmStatic
    fun galleryStartWatch() {
        activity?.let { act -> CtkGalleryStorage.startWatch(act) { nativeGalleryChanged() } }
    }

    @JvmStatic
    fun galleryStopWatch() {
        activity?.let { CtkGalleryStorage.stopWatch(it) }
    }

    @JvmStatic
    fun openUri(uri: String): Boolean {
        val activity = activity ?: return false
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(uri)).addCategory(Intent.CATEGORY_BROWSABLE)
        activity.runOnUiThread {
            try { activity.startActivity(intent) } catch (_: ActivityNotFoundException) {}
        }
        return true
    }

    @JvmStatic
    fun shareFiles(names: Array<String>, payloads: Array<ByteArray>): Boolean = try {
        val activity = activity!!
        if (names.isEmpty() || names.size != payloads.size) false
        else {
            val uris = ArrayList<Uri>(names.size)
            for (i in names.indices) uris += CtkClipboardProvider.publishFile(activity, names[i], payloads[i])
            val mime = if (uris.size == 1) activity.contentResolver.getType(uris[0]) ?: "application/octet-stream" else "*/*"
            val intent = Intent(if (uris.size == 1) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE).apply {
                type = mime
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                if (uris.size == 1) putExtra(Intent.EXTRA_STREAM, uris[0]) else putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
                clipData = ClipData.newUri(activity.contentResolver, names[0], uris[0]).also { c ->
                    for (i in 1 until uris.size) c.addItem(ClipData.Item(uris[i]))
                }
            }
            val chooser = Intent.createChooser(intent, null).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            activity.runOnUiThread { try { activity.startActivity(chooser) } catch (_: ActivityNotFoundException) {} }
            true
        }
    } catch (_: Exception) {
        false
    }

    private fun clipboard(): ClipboardManager? = activity?.getSystemService(ClipboardManager::class.java)

    @JvmStatic
    fun clipboardTypes(): Array<String> {
        val description = clipboard()?.primaryClipDescription ?: return emptyArray()
        return arrayOf(description.extras?.getString(APP_TYPE).orEmpty()) + Array(description.mimeTypeCount) { description.getMimeType(it) }
    }

    @JvmStatic
    fun clipboardRead(): Array<String?> {
        val activity = activity ?: return emptyArray()
        val clip = clipboard()?.primaryClip ?: return emptyArray()
        val extras = clip.description.extras
        val fields = arrayListOf(extras?.getString(APP_TYPE), extras?.getString(APP_DATA))
        for (index in 0 until clip.itemCount) {
            val item = clip.getItemAt(index)
            val uri = item.uri
            if (uri == null) fields += listOf("text/plain", item.coerceToText(activity)?.toString(), null, null)
            else fields += listOf(activity.contentResolver.getType(uri) ?: "application/octet-stream", null, uri.toString(), displayName(activity, uri))
        }
        return fields.toTypedArray()
    }

    @JvmStatic
    fun clipboardWrite(text: String?, png: ByteArray?, appType: String?, appData: String?): Boolean = try {
        val activity = activity!!
        val label = activity.applicationInfo.loadLabel(activity.packageManager)
        val clip = if (png != null) ClipData.newUri(activity.contentResolver, label, CtkClipboardProvider.publish(activity, png))
            else ClipData.newPlainText(label, text!!)
        if (appType != null) clip.description.extras = PersistableBundle().apply { putString(APP_TYPE, appType); putString(APP_DATA, appData) }
        clipboard()!!.setPrimaryClip(clip)
        true
    } catch (_: Exception) {
        false
    }

    private fun background(name: String, body: () -> Unit) = Thread(body, name).start()

    private fun uriStrings(uris: List<Uri>) = Array(uris.size) { uris[it].toString() }

    private fun displayNames(context: Context, uris: List<Uri>) = Array(uris.size) { displayName(context, uris[it]) }

    private fun datesTaken(context: Context, uris: List<Uri>) = LongArray(uris.size) { index ->
        runCatching {
            context.contentResolver.query(uris[index], arrayOf(MediaStore.MediaColumns.DATE_TAKEN), null, null, null)?.use {
                if (it.moveToFirst() && !it.isNull(0)) it.getLong(0) else null
            }
        }.getOrNull()?.takeIf { it > 0 }?.let { it + TimeZone.getDefault().getOffset(it) } ?: 0L
    }

    private fun displayName(context: Context, uri: Uri): String =
        queryDisplayName(context, uri)
            ?: uri.lastPathSegment?.substringAfterLast(':')?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
            ?: uri.lastPathSegment.orEmpty()

    private fun queryDisplayName(context: Context, uri: Uri): String? {
        val tree = runCatching { DocumentsContract.isTreeUri(uri) }.getOrDefault(false)
        val queryUri = if (tree) {
            runCatching {
                DocumentsContract.buildDocumentUriUsingTree(uri, DocumentsContract.getTreeDocumentId(uri))
            }.getOrDefault(uri)
        } else {
            uri
        }
        val column = if (tree) DocumentsContract.Document.COLUMN_DISPLAY_NAME else OpenableColumns.DISPLAY_NAME
        return runCatching {
            context.contentResolver.query(queryUri, arrayOf(column), null, null, null)?.use {
                if (it.moveToFirst()) it.getString(0)?.takeIf { name -> name.isNotBlank() } else null
            }
        }.getOrNull()
    }

    @JvmStatic
    fun raiseAccessibilityEvents() {
        host?.let { view -> view.post { nativeAccessibilityRaise(view) } }
    }

    @JvmStatic
    fun finish() {
        activity?.let { it.runOnUiThread { it.finishAndRemoveTask() } }
    }

    @JvmStatic private external fun nativeAttach(surfaces: Array<Surface>)
    @JvmStatic private external fun nativeRevoke(presence: Int, detached: Boolean): Boolean
    @JvmStatic private external fun nativeRevokeCanvas(wait: Boolean)
    @JvmStatic private external fun nativeReplaceCanvasSurface(surface: Surface)
    @JvmStatic private external fun nativeSample(presence: Int, ints: IntArray, floats: FloatArray, barsVisible: Boolean): LongArray?
    @JvmStatic private external fun nativeCommitPlacement(presence: Int, generation: Long, applied: Boolean): Boolean
    @JvmStatic private external fun nativeMotion(
        joinedPresence: Int, fromPanel: Boolean, event: MotionEvent, classification: Int,
        predicted: Boolean, predictionAvailable: Boolean, displayRotation: Int,
    )
    @JvmStatic private external fun nativeFlushMotion(presence: Int, discard: Boolean): Boolean
    @JvmStatic private external fun nativeDrag(action: Int, x: Float, y: Float, mimeTypes: Array<String>): Boolean
    @JvmStatic private external fun nativeAccessibilityNode(view: View, virtualViewId: Int): AccessibilityNodeInfo?
    @JvmStatic private external fun nativeAccessibilityFocus(view: View, focus: Int): AccessibilityNodeInfo?
    @JvmStatic private external fun nativeAccessibilityAction(view: View, virtualViewId: Int, action: Int, arguments: Bundle?): Boolean
    @JvmStatic private external fun nativeAccessibilityHover(view: View, action: Int, x: Float, y: Float): Boolean
    @JvmStatic private external fun nativeAccessibilityRaise(view: View)
    @JvmStatic private external fun nativeDropped(x: Float, y: Float, uris: Array<String>, names: Array<String>)
    @JvmStatic private external fun nativeIme(kind: Int, text: String, before: Int, after: Int)
    @JvmStatic private external fun nativeKey(keyCode: Int, unicode: Int, metaState: Int, down: Boolean, repeatCount: Int): Boolean
    @JvmStatic private external fun nativeChosen(id: Int, opens: Boolean, uris: Array<String>?, names: Array<String>?, taken: LongArray?)
    @JvmStatic private external fun nativeOpened(uris: Array<String>, names: Array<String>)
    @JvmStatic private external fun nativeLocalesChanged()
    @JvmStatic private external fun nativeLifecycle(presence: Int, callback: Int)
    @JvmStatic private external fun nativeTrimMemory(level: Int)
    @JvmStatic private external fun nativeBack()
    @JvmStatic private external fun nativeFocusChanged(presence: Int, focused: Boolean)
    @JvmStatic private external fun nativeBackGesture(phase: Int, progress: Float)
    @JvmStatic private external fun nativeGalleryChanged()
    @JvmStatic private external fun nativeDisplay(sdk: Int, wideGamut: Boolean, hdrTypes: IntArray, ratioAvailable: Boolean, ratio: Float, highestRatio: Float, displayId: Int, hosted: Boolean, hostDisplayId: Int)
    @JvmStatic private external fun nativeTouchSettings(presence: Int, scaledTouchSlopPx: Float, density: Float, longPressMs: Int, doubleTapMs: Int)
    @JvmStatic private external fun nativeAppearance(presence: Int, uiMode: Int)
}

internal fun rotationAnimationForSdk(sdkInt: Int): Int =
    if (sdkInt >= 35) WindowManager.LayoutParams.ROTATION_ANIMATION_JUMPCUT
    else WindowManager.LayoutParams.ROTATION_ANIMATION_SEAMLESS

internal fun isHistoryShortcutWhileTyping(typing: Boolean, keyCode: Int, metaState: Int): Boolean =
    typing && metaState and KeyEvent.META_CTRL_ON != 0 && (keyCode == KeyEvent.KEYCODE_Z || keyCode == KeyEvent.KEYCODE_Y)

private const val CHOOSER_REQUEST = 0x4300
private const val CHOOSER_IDS = 256

internal data class Chooser(val id: Int, val opens: Boolean)

internal fun chooserRequest(chooser: Chooser): Int =
    CHOOSER_REQUEST + chooser.id + if (chooser.opens) CHOOSER_IDS else 0

internal fun chooserOf(requestCode: Int): Chooser? =
    (requestCode - CHOOSER_REQUEST).takeIf { it in 0 until 2 * CHOOSER_IDS }?.let { Chooser(it % CHOOSER_IDS, it >= CHOOSER_IDS) }

internal fun resolvedSurfaceRotation(surfaceRotation: Int, surfaceDisplayId: Int, displayId: Int, displayRotation: Int): Int =
    if (displayId != surfaceDisplayId) displayRotation else surfaceRotation

internal class AdjustmentBounds(val generation: Long, val sceneSeq: Long, val sampleSeq: Long, val coords: IntArray) {
    fun samePixels(other: AdjustmentBounds): Boolean = generation == other.generation && coords.contentEquals(other.coords)

    override fun equals(other: Any?): Boolean =
        other is AdjustmentBounds && samePixels(other) && sceneSeq == other.sceneSeq && sampleSeq == other.sampleSeq

    override fun hashCode(): Int = ((generation.hashCode() * 31 + sceneSeq.hashCode()) * 31 + sampleSeq.hashCode()) * 31 + coords.contentHashCode()
}

internal class MainAdjustmentBoundsStore(private val onApplied: (AdjustmentBounds?) -> Unit = {}) {
    private val lock = Any()
    private var binding = 0
    private var post: ((Runnable) -> Unit)? = null
    private var published = 0L
    private var pending: AdjustmentBounds? = null
    private var scheduled = false
    private var applied: AdjustmentBounds? = null

    fun currentBounds(): AdjustmentBounds? = synchronized(lock) { applied }

    fun bind(presence: Int, poster: (Runnable) -> Unit) {
        synchronized(lock) {
            binding = presence
            post = poster
            scheduled = false
        }
        clear(presence)
    }

    fun clear(presence: Int) = publish(presence, 0L)

    fun publish(presence: Int, generation: Long) {
        synchronized(lock) {
            if (presence != binding) return
            published = generation
            if (pending?.generation != generation) pending = null
            val shown = applied ?: return
            if (shown.generation == generation) return
            applied = null
        }
        onApplied(null)
    }

    fun offer(bounds: AdjustmentBounds) {
        val (poster, presence) = synchronized(lock) {
            val poster = post ?: return
            pending = bounds
            if (scheduled) return
            scheduled = true
            poster to binding
        }
        poster(Runnable { flush(presence) })
    }

    private fun flush(presence: Int) {
        val next = synchronized(lock) {
            if (presence != binding) return
            scheduled = false
            val offered = pending ?: return
            pending = null
            if (offered.generation != published || applied?.samePixels(offered) == true) return
            applied = offered
            offered
        }
        onApplied(next)
    }
}

internal class MotionJoin(
    private val postAtFront: (Runnable) -> Unit,
    private val cancelPost: (Runnable) -> Unit,
    private val flush: (discard: Boolean) -> Boolean,
    private val onDrained: () -> Unit,
) {
    var attached = false
        private set
    private var posted = false
    val drained: Boolean get() = !posted
    private val release = object : Runnable {
        override fun run() {
            if (!attached) return
            posted = flush(false)
            if (posted) postAtFront(this) else onDrained()
        }
    }

    fun attach() {
        attached = true
    }

    fun motionJoined() {
        if (posted) return
        posted = true
        postAtFront(release)
    }

    fun detach() {
        if (!attached) return
        attached = false
        posted = false
        cancelPost(release)
        flush(true)
    }
}

private const val PANEL_FLAGS =
    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
    WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM or WindowManager.LayoutParams.FLAG_SPLIT_TOUCH
private val NO_RECTS = IntArray(0)

internal fun controlPanelSupported(sdkInt: Int): Boolean = sdkInt >= 35

internal fun panelMotionOffset(panelOrigin: IntArray, mainOrigin: IntArray): FloatArray =
    floatArrayOf((panelOrigin[0] - mainOrigin[0]).toFloat(), (panelOrigin[1] - mainOrigin[1]).toFloat())

private inline fun IntArray.forEachRect(action: (left: Int, top: Int, right: Int, bottom: Int) -> Unit) {
    for (start in 0..size - 4 step 4) action(this[start], this[start + 1], this[start + 2], this[start + 3])
}

internal fun projectPanelRects(coords: IntArray, mainOrigin: IntArray, panelOrigin: IntArray, mainVisible: IntArray, panelVisible: IntArray): IntArray {
    val inPanel = offsetRects(intersectRectCoords(coords, mainVisible), mainOrigin[0] - panelOrigin[0], mainOrigin[1] - panelOrigin[1])
    return intersectRectCoords(inPanel, panelVisible)
}

internal fun offsetRects(coords: IntArray, dx: Int, dy: Int): IntArray =
    IntArray(coords.size) { index -> coords[index] + if (index % 2 == 0) dx else dy }

internal fun intersectRectCoords(a: IntArray, b: IntArray): IntArray {
    val common = ArrayList<Int>()
    a.forEachRect { aLeft, aTop, aRight, aBottom ->
        b.forEachRect { bLeft, bTop, bRight, bBottom ->
            val left = maxOf(aLeft, bLeft)
            val top = maxOf(aTop, bTop)
            val right = minOf(aRight, bRight)
            val bottom = minOf(aBottom, bBottom)
            if (right > left && bottom > top) common += listOf(left, top, right, bottom)
        }
    }
    return common.toIntArray()
}

private fun rectsOf(coords: IntArray): List<Rect> = buildList {
    coords.forEachRect { left, top, right, bottom -> add(Rect(left, top, right, bottom)) }
}

private fun regionOf(coords: IntArray): Region = Region().apply { rectsOf(coords).forEach { union(it) } }

internal class PanelPlacement {
    val mainOrigin = IntArray(2)
    val panelOrigin = IntArray(2)
    val panelInSurface = IntArray(2)
    val mainVisible = IntArray(4)
    val panelVisible = IntArray(4)
    private val parts = arrayOf(mainOrigin, panelOrigin, panelInSurface, mainVisible, panelVisible)

    fun matches(other: PanelPlacement): Boolean = parts.contentDeepEquals(other.parts)

    fun set(other: PanelPlacement) = parts.forEachIndexed { index, part -> other.parts[index].copyInto(part) }

    fun project(coords: IntArray): IntArray = projectPanelRects(coords, mainOrigin, panelOrigin, mainVisible, panelVisible)
}

internal class PanelProjection<Surface : Any>(
    private val applyRegion: (Surface, IntArray) -> Unit,
    private val applyExclusions: (IntArray) -> Unit,
) {
    private var surface: Surface? = null
    private var bounds: AdjustmentBounds? = null
    private var mainExclusions = NO_RECTS
    private val placement = PanelPlacement()
    private var region = NO_RECTS
    val applied: Boolean get() = surface != null

    fun update(surface: Surface, bounds: AdjustmentBounds?, mainExclusions: IntArray, placement: PanelPlacement) {
        val replaced = surface !== this.surface
        val sameRects = bounds === this.bounds && mainExclusions.contentEquals(this.mainExclusions)
        if (!replaced && sameRects && placement.matches(this.placement)) return
        val controls = placement.project(bounds?.coords ?: NO_RECTS)
        val region = offsetRects(controls, placement.panelInSurface[0], placement.panelInSurface[1])
        if (replaced || !region.contentEquals(this.region)) applyRegion(surface, region)
        applyExclusions(intersectRectCoords(placement.project(mainExclusions), controls))
        this.surface = surface
        this.bounds = bounds
        this.mainExclusions = mainExclusions
        this.region = region
        this.placement.set(placement)
    }
}

internal class OpenStreams {
    private val touching = mutableSetOf<Int>()
    private val hovering = mutableSetOf<Int>()
    private val pressing = mutableSetOf<Int>()
    val closed: Boolean get() = touching.isEmpty() && hovering.isEmpty() && pressing.isEmpty()

    fun record(deviceId: Int, action: Int, buttonState: Int) {
        when (action) {
            MotionEvent.ACTION_DOWN -> touching += deviceId
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> touching -= deviceId
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> hovering += deviceId
            MotionEvent.ACTION_HOVER_EXIT -> hovering -= deviceId
        }
        val ended = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL || action == MotionEvent.ACTION_HOVER_EXIT
        if (buttonState != 0 && !ended) pressing += deviceId else pressing -= deviceId
    }
}

internal class ControlPanel<Panel : Any>(
    postAtFront: (Runnable) -> Unit,
    cancelPost: (Runnable) -> Unit,
    flush: (discard: Boolean) -> Boolean,
    private val add: () -> Panel,
    private val remove: (Panel) -> Unit,
) {
    val join = MotionJoin(postAtFront, cancelPost, flush, onDrained = ::settle)
    private var streams = OpenStreams()
    private var exploring = false
    private var failed = false
    var panel: Panel? = null
        private set
    val accepting: Boolean get() = join.attached && !exploring

    fun explore(active: Boolean) {
        exploring = active
        if (!active && panel == null) attempt { panel = add() }
        settle()
    }

    fun open(opened: Panel, acceptTouches: () -> Unit) {
        if (opened !== panel || join.attached) return
        attempt {
            join.attach()
            acceptTouches()
        }
    }

    inline fun attempt(step: () -> Unit) {
        if (failed) return
        try {
            step()
        } catch (_: RuntimeException) {
            failed = true
            settle()
        }
    }

    inline fun receive(from: Panel, deviceId: Int, action: Int, buttonState: Int, deliver: () -> Unit): Boolean {
        if (from !== panel) return false
        streams.record(deviceId, action, buttonState)
        deliver()
        settle()
        return true
    }

    private fun settle() {
        if ((failed || exploring) && streams.closed && join.drained) retire()
    }

    fun retire() {
        val retired = panel ?: return
        panel = null
        streams = OpenStreams()
        join.detach()
        remove(retired)
    }
}

internal fun shouldHostHdrCanvas(sdkInt: Int, hdrTypes: IntArray, ratioAvailable: Boolean, highestRatio: Float): Boolean =
    sdkInt >= 35 && ratioAvailable && hdrTypes.any { it == 2 || it == 4 } && (sdkInt < 36 || (highestRatio.isFinite() && highestRatio > 1f))

internal data class ResizeStep(val relayout: Boolean, val ready: Boolean, val retryInvalidate: Boolean)

internal class HostedCanvasResize {
    var requestedWidth = 0; private set
    var requestedHeight = 0; private set
    var confirmedWidth = 0; private set
    var confirmedHeight = 0; private set

    fun onInitialRequest(width: Int, height: Int) {
        requestedWidth = width.coerceAtLeast(1); requestedHeight = height.coerceAtLeast(1)
        confirmedWidth = 0; confirmedHeight = 0
    }

    fun onSurfaceLost() { confirmedWidth = 0; confirmedHeight = 0 }

    fun onSurfaceChanged(width: Int, height: Int): Boolean {
        confirmedWidth = width.coerceAtLeast(0); confirmedHeight = height.coerceAtLeast(0)
        return confirmedWidth == requestedWidth && confirmedHeight == requestedHeight
    }

    fun preparePlacement(natWidth: Int, natHeight: Int): ResizeStep {
        val w = natWidth.coerceAtLeast(1); val h = natHeight.coerceAtLeast(1)
        val relayout = requestedWidth != w || requestedHeight != h
        if (relayout) { requestedWidth = w; requestedHeight = h }
        val confirmed = confirmedWidth == w && confirmedHeight == h
        return ResizeStep(relayout, !relayout && confirmed, relayout && confirmed)
    }
}

internal class HdrRatioBinding<D : Any, L : Any> {
    private var presence = 0
    private var displayId = -1
    private var display: D? = null
    private var listener: L? = null
    private var generation = 0L

    fun isBoundTo(presence: Int, displayId: Int): Boolean = listener != null && this.presence == presence && this.displayId == displayId

    fun bind(presence: Int, displayId: Int, display: D, register: (D, (D) -> Unit) -> L?, unregister: (D, L) -> Unit, onChanged: (Int, Int) -> Unit) {
        if (listener != null && this.presence == presence && this.displayId == displayId && this.display === display) return
        unbind(unregister)
        val token = ++generation
        val registered = runCatching {
            register(display) { if (listener != null && generation == token && this.presence == presence && this.displayId == displayId) onChanged(presence, displayId) }
        }.getOrNull() ?: return
        this.presence = presence; this.displayId = displayId; this.display = display; this.listener = registered
    }

    fun unbind(unregister: (D, L) -> Unit) {
        generation++
        val prevDisplay = display; val prevListener = listener
        presence = 0; displayId = -1; display = null; listener = null
        if (prevDisplay != null && prevListener != null) runCatching { unregister(prevDisplay, prevListener) }
    }

    fun unbindIfPresence(presence: Int, unregister: (D, L) -> Unit) { if (this.presence == presence) unbind(unregister) }
}

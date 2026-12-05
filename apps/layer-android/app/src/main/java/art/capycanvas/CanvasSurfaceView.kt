package art.capycanvas

import android.content.Context
import android.hardware.input.InputManager
import android.os.Build
import android.os.SystemClock
import android.util.LongSparseArray
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.MotionPredictor
import android.view.PointerIcon
import android.view.Surface
import android.view.SurfaceHolder
import android.view.ViewConfiguration
import android.view.SurfaceView
import androidx.core.util.size
import org.json.JSONArray
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.sin

internal const val AMOTION_EVENT_TOOL_TYPE_PALM = 5

private fun MotionEvent.sampleTimeNanos(history: Int = -1): Long = if (Build.VERSION.SDK_INT >= 34) {
    if (history < 0) eventTimeNanos else getHistoricalEventTimeNanos(history)
} else {
    (if (history < 0) eventTime else getHistoricalEventTime(history)) * 1_000_000L
}

/** Separate compositor layer, not a texture embedded in Compose's renderer. */
class CanvasSurfaceView(context: Context, private val host: CanvasHost,
    private val chromeHitTest: (Float, Float) -> Boolean = { _, _ -> false }) : SurfaceView(context), SurfaceHolder.Callback {
    private class Contact(val tool: Int, val button: Int, var x: Double, var y: Double)
    private val contacts = LongSparseArray<Contact>()
    private fun cancelContact(index: Int, time: Long) {
        val id = contacts.keyAt(index)
        val contact = contacts.valueAt(index)
        if (pickerContact == id) cancelPickerHold()
        contacts.removeAt(index)
        val samples = host.pointerBuffer(9)
        samples.fill(0.0, 0, 9)
        samples[0] = contact.x; samples[1] = contact.y
        samples[7] = time.toDouble(); samples[8] = 4.0
        host.pointer(id, contact.tool, contact.button, samples, 9)
    }
    private fun cancelContacts(time: Long = SystemClock.uptimeMillis() * 1_000_000L) {
        while (contacts.size > 0) cancelContact(contacts.size - 1, time)
        predictor = null; predictionDevice = null
    }
    private var pickerHold: Runnable? = null
    private var pickerContact = -1L
    private var pickerX=0f
    private var pickerY=0f
    private fun cancelPickerHold() { pickerHold?.let(::removeCallbacks);pickerHold=null;pickerContact=-1L }
    private fun pickerTouch(id: Long, phase: Int, x: Float, y: Float, directFinger: Boolean) {
        if (phase == 1) {
            cancelPickerHold()
            if (!directFinger || contacts.size != 1) return
            pickerContact = id; pickerX = x; pickerY = y
            val metrics=resources.displayMetrics
            val physical = metrics.ydpi.takeIf { it.isFinite() && it > 0f }?.let {
                JSONArray(listOf(metrics.heightPixels / metrics.density, metrics.heightPixels * 25.4f / it))
            }
            val offset=(org.json.JSONTokener(Native.dialogUi(obj("kind" to "finger_loupe_offset", "display" to physical, "scale" to metrics.density).toString())).nextValue() as Number).toFloat()
            pickerHold=Runnable {
                pickerHold=null
                host.input(obj("type" to "color_picker_hold","id" to id,"position" to JSONArray(listOf(pickerX,pickerY)),"offset" to offset))
            }.also { postDelayed(it,ViewConfiguration.getLongPressTimeout().toLong()) }
        } else if (pickerContact == id && (phase == 3 || phase == 4 ||
            phase == 2 && kotlin.math.hypot(x - pickerX, y - pickerY) > ViewConfiguration.get(context).scaledTouchSlop)) {
            cancelPickerHold()
        }
    }
    private var attached = false
    private var predictor: MotionPredictor? = null
    private var predictionDevice: Int? = null
    private var predictionProbe: MotionPredictor? = null
    private val inputManager = context.getSystemService(InputManager::class.java)
    private val inputDevices = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(deviceId: Int) = refreshPredictionAvailability()
        override fun onInputDeviceChanged(deviceId: Int) = refreshPredictionAvailability()
        override fun onInputDeviceRemoved(deviceId: Int) {
            if (predictionDevice == deviceId) { predictor = null; predictionDevice = null }
            refreshPredictionAvailability()
        }
    }
    init {
        holder.addCallback(this)
        isFocusable = true
        isFocusableInTouchMode = true
        defaultFocusHighlightEnabled = false
        isLongClickable = false
        pointerIcon = PointerIcon.getSystemIcon(context, PointerIcon.TYPE_NULL)
    }
    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        inputManager.registerInputDeviceListener(inputDevices, handler)
        refreshPredictionAvailability()
    }
    override fun onDetachedFromWindow() {
        if (Build.VERSION.SDK_INT >= 30) requestUnbufferedDispatch(InputDevice.SOURCE_CLASS_NONE)
        inputManager.unregisterInputDeviceListener(inputDevices)
        predictionProbe = null
        cancelContacts()
        super.onDetachedFromWindow()
    }
    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (!hasWindowFocus) cancelContacts()
        if (!hasWindowFocus && Build.VERSION.SDK_INT >= 30) requestUnbufferedDispatch(InputDevice.SOURCE_CLASS_NONE)
        if (hasWindowFocus) refreshPredictionAvailability()
    }
    internal fun refreshPredictionAvailability() {
        val available = if (Build.VERSION.SDK_INT >= 34) {
            val probe = predictionProbe ?: MotionPredictor(context).also { predictionProbe = it }
            inputManager.inputDeviceIds.any { id ->
                val device = inputManager.getInputDevice(id)
                device != null && device.supportsSource(InputDevice.SOURCE_STYLUS) &&
                    probe.isPredictionAvailable(id, InputDevice.SOURCE_STYLUS)
            }
        } else false
        host.updatePredictionAvailability(available)
    }
    override fun onResolvePointerIcon(event: MotionEvent, pointerIndex: Int): PointerIcon? =
        pointerIconAt(event.getX(pointerIndex), event.getY(pointerIndex))
    internal fun pointerIconAt(x: Float, y: Float): PointerIcon? {
        if (chromeHitTest(x, y)) return null
        if (host.fillGesture()?.optBoolean("resize_cursor") == true)
            return PointerIcon.getSystemIcon(context, PointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW)
        val cursor = host.snapshot?.optString("navigation_cursor")
        return PointerIcon.getSystemIcon(context, when(cursor) {
            "pan" -> PointerIcon.TYPE_GRAB
            "zoom", "zoom_out" -> PointerIcon.TYPE_ZOOM_IN.takeIf { cursor == "zoom" } ?: PointerIcon.TYPE_ZOOM_OUT
            "rotate" -> PointerIcon.TYPE_CROSSHAIR
            else -> PointerIcon.TYPE_NULL
        })
    }
    override fun surfaceCreated(holder: SurfaceHolder) = Unit
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        val density = resources.displayMetrics.density
        display?.let { host.displayRefresh(it.refreshRate) }
        if (!attached) {
            host.hdr.bindSurface(this)
            val requested = display?.supportedModes?.maxOfOrNull { it.refreshRate }?.coerceAtMost(120f) ?: 60f
            if (Build.VERSION.SDK_INT >= 30) holder.surface.setFrameRate(requested, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
            host.attach(holder.surface, width, height, density, display?.refreshRate ?: requested)
            attached = true
        } else host.resize(width, height, density)
    }
    override fun surfaceDestroyed(holder: SurfaceHolder) {
        host.retirePhoneContacts()
        cancelContacts()
        host.hdr.unbindSurface(this)
        if (attached) { host.detach(); attached = false }
    }
    private var penButtons = 0
    private fun penButtons(event: MotionEvent) {
        val tool = event.getToolType(0)
        if (tool != MotionEvent.TOOL_TYPE_STYLUS && tool != MotionEvent.TOOL_TYPE_ERASER) return
        val state = event.buttonState
        val next = (if (state and (MotionEvent.BUTTON_STYLUS_PRIMARY or MotionEvent.BUTTON_SECONDARY) != 0) 1 else 0) or
            (if (state and (MotionEvent.BUTTON_STYLUS_SECONDARY or MotionEvent.BUTTON_TERTIARY) != 0) 2 else 0)
        val changed = next xor penButtons
        penButtons = next
        for ((bit, button) in listOf(1 to "primary", 2 to "secondary"))
            if (changed and bit != 0) host.input(obj("type" to "pen_button", "button" to button, "pressed" to (next and bit != 0)))
    }
    override fun onTouchEvent(event: MotionEvent): Boolean {
        penButtons(event)
        if (event.actionMasked == MotionEvent.ACTION_CANCEL) {
            // Compose can synthesize cancellation with device/id/source zero
            // and TOOL_TYPE_UNKNOWN. End the captured native contacts, never
            // reinterpret that empty record as a new pen's cancellation.
            cancelContacts(event.sampleTimeNanos())
            return true
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            requestUnbufferedDispatch(event)
            parent.requestDisallowInterceptTouchEvent(true)
            requestFocus()
        }
        val action = event.actionMasked
        val all = action == MotionEvent.ACTION_MOVE
        val first = if (all) 0 else event.actionIndex
        val last = if (all) event.pointerCount - 1 else first
        for (i in first..last) {
            val phase = when (action) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> 1
                MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> if (Build.VERSION.SDK_INT >= 33 && event.flags and MotionEvent.FLAG_CANCELED != 0) 4 else 3
                else -> 2
            }
            send(event, i, phase, action == MotionEvent.ACTION_MOVE)
        }
        if (!host.nativePredictionEnabled) {
            predictor = null; predictionDevice = null
        } else if (Build.VERSION.SDK_INT >= 34 && event.isFromSource(InputDevice.SOURCE_STYLUS)) {
            if (action == MotionEvent.ACTION_DOWN && (predictor == null || predictionDevice != event.deviceId)) {
                val native = MotionPredictor(context)
                predictor = native.takeIf { it.isPredictionAvailable(event.deviceId, event.source) }
                predictionDevice = event.deviceId
                refreshPredictionAvailability()
            }
            predictor?.let { native ->
                try {
                    native.record(event)
                    if (action == MotionEvent.ACTION_MOVE) {
                        val target = System.nanoTime() + (1_000_000_000 / (display?.refreshRate ?: 60f)).toLong()
                        native.predict(target)?.let { predicted ->
                            try { send(predicted, 0, 2, true, predicted = true) } finally { predicted.recycle() }
                        }
                    }
                } catch (_: IllegalArgumentException) {
                    // Device switches/cancelled system gestures can invalidate
                    // a predictor; raw input and core feedback still work.
                    predictor = null
                }
            }
        }
        return true
    }
    override fun onHoverEvent(event: MotionEvent): Boolean {
        penButtons(event)
        // Hover otherwise waits for the UI vsync before reaching our separate
        // canvas Looper. The touch-only request on pen-down cannot cover it.
        if (Build.VERSION.SDK_INT >= 30) requestUnbufferedDispatch(
            if (event.actionMasked == MotionEvent.ACTION_HOVER_EXIT) InputDevice.SOURCE_CLASS_NONE
            else InputDevice.SOURCE_CLASS_POINTER
        )
        if (event.actionMasked == MotionEvent.ACTION_HOVER_EXIT) {
            barrelTwistDevice = -1
            host.chrome(obj("kind" to "refresh"))
            host.input(obj("type" to "cursor_leave"))
        } else if (host.workspaceInteraction?.bubbles?.hovering != true) {
            host.chrome(obj("kind" to "motion"))
            send(event, 0, 0, true)
        }
        return true
    }
    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        penButtons(event)
        if (event.actionMasked == MotionEvent.ACTION_SCROLL) {
            // Use the same key-modified scroll semantics through a native query
            // boundary, rather than implementing camera math in Kotlin.
            host.scroll(event.x, event.y, event.getAxisValue(MotionEvent.AXIS_HSCROLL),
                -event.getAxisValue(MotionEvent.AXIS_VSCROLL), event.metaState and KeyEvent.META_CTRL_ON != 0, event.metaState and KeyEvent.META_SHIFT_ON != 0)
            return true
        }
        return super.onGenericMotionEvent(event)
    }
    private fun send(event: MotionEvent, index: Int, phase: Int, history: Boolean, predicted: Boolean = false) {
        val id = pointerContactId(event, index)
        if (event.getToolType(index) == AMOTION_EVENT_TOOL_TYPE_PALM) {
            if (!predicted) {
                val captured = contacts.indexOfKey(id)
                if (captured >= 0) cancelContact(captured, event.sampleTimeNanos())
            }
            return
        }
        if (phase in 2..4 && contacts.indexOfKey(id) < 0) return
        if (!predicted && (event.getToolType(index) == MotionEvent.TOOL_TYPE_STYLUS || event.getToolType(index) == MotionEvent.TOOL_TYPE_ERASER))
            host.registerPen(event, index, display?.rotation ?: 0)
        val indirect = event.isFromSource(InputDevice.SOURCE_MOUSE) || event.isFromSource(InputDevice.SOURCE_TOUCHPAD)
        val tool = when (event.getToolType(index)) {
            MotionEvent.TOOL_TYPE_STYLUS -> 0
            MotionEvent.TOOL_TYPE_MOUSE -> 1
            MotionEvent.TOOL_TYPE_ERASER -> 2
            MotionEvent.TOOL_TYPE_FINGER -> if (indirect && !event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) 1 else 3
            else -> if (indirect) 1 else 0
        }
        val button = if (event.buttonState and (MotionEvent.BUTTON_TERTIARY or MotionEvent.BUTTON_SECONDARY) != 0 && tool == 1) 1 else 0
        val count = if (history) event.historySize else 0
        val used = (count + 1) * 9
        val samples = host.pointerBuffer(used)
        val twist = tool == 0 && measuresBarrelTwist(event, index)
        packPointerSamples(event, index, phase, count, tool == 1, twist, samples)
        if (twist) {
            if (predicted) for (h in 0..count) samples[h * 9 + 5] = lastBarrelTwist
            else lastBarrelTwist = samples[count * 9 + 5]
        }
        if (!predicted) {
            val x = samples[count * 9]; val y = samples[count * 9 + 1]
            when (phase) {
                1 -> contacts.put(id, Contact(tool, button, x, y))
                2 -> contacts[id]?.let { it.x = x; it.y = y }
                3, 4 -> contacts.remove(id)
            }
            pickerTouch(id, phase, x.toFloat(), y.toFloat(), tool == 3 && !indirect)
        }
        val deviceFlags = pointerDeviceFlags(event, index, twist)
        host.pointer(id, tool, button, samples, used, predicted, deviceFlags)
    }

    private var barrelTwistDevice = -1
    private var lastBarrelTwist = 0.0

    private fun measuresBarrelTwist(event: MotionEvent, index: Int): Boolean {
        if (event.device?.getMotionRange(MotionEvent.AXIS_RZ, event.source) == null) return false
        if (barrelTwistDevice != event.deviceId && event.getAxisValue(MotionEvent.AXIS_RZ, index) != 0f) {
            barrelTwistDevice = event.deviceId
        }
        return barrelTwistDevice == event.deviceId
    }
}

internal fun pointerDeviceFlags(event: MotionEvent, index: Int, barrelTwist: Boolean): Int {
    val pen = event.getToolType(index) == MotionEvent.TOOL_TYPE_STYLUS || event.getToolType(index) == MotionEvent.TOOL_TYPE_ERASER
    val indirect = event.isFromSource(InputDevice.SOURCE_MOUSE) || event.isFromSource(InputDevice.SOURCE_TOUCHPAD)
    return (if (event.getToolType(index) == MotionEvent.TOOL_TYPE_UNKNOWN && !indirect) 0x04 else 0) or
        (if (pen && indirect) 0x40 else 0) or (if (barrelTwist) 0x80 else 0)
}

internal fun pointerContactId(event: MotionEvent, index: Int) =
    (event.deviceId.toLong().and(0xffffffffL) shl 16) or event.getPointerId(index).toLong()

internal fun androidPenFrame(rotation: Int) = obj(
    "swap" to (rotation % 2 != 0),
    "reverse_horizontal" to (rotation == 2 || rotation == 3),
    "reverse_vertical" to (rotation == 1 || rotation == 2),
)

/** Shared packing for real, historical and Android-predicted samples. */
internal fun packPointerSamples(event: MotionEvent, index: Int, phase: Int, historySize: Int,
    mouse: Boolean, barrelTwist: Boolean, samples: DoubleArray) {
    for (h in 0..historySize) {
        val historical = h < historySize
        fun axis(axis: Int): Float = if (historical) event.getHistoricalAxisValue(axis, index, h) else event.getAxisValue(axis, index)
        val tilt = axis(MotionEvent.AXIS_TILT)
        val orientation = axis(MotionEvent.AXIS_ORIENTATION)
        val lean = sin(tilt)
        val upright = cos(tilt).coerceAtLeast(0f)
        val time = event.sampleTimeNanos(if (historical) h else -1)
        val offset = h * 9
        samples[offset] = (if (historical) event.getHistoricalX(index, h) else event.getX(index)).toDouble()
        samples[offset + 1] = (if (historical) event.getHistoricalY(index, h) else event.getY(index)).toDouble()
        samples[offset + 2] = if (mouse) 1.0 else (if (historical) event.getHistoricalPressure(index, h) else event.getPressure(index)).toDouble()
        // Android azimuth points toward the tip; shared tilt points toward the barrel.
        samples[offset + 3] = atan2(-sin(orientation) * lean, upright).toDouble()
        samples[offset + 4] = atan2(cos(orientation) * lean, upright).toDouble()
        samples[offset + 5] = if (barrelTwist) axis(MotionEvent.AXIS_RZ).toDouble() else 0.0
        samples[offset + 6] = axis(MotionEvent.AXIS_DISTANCE).toDouble()
        samples[offset + 7] = time.toDouble()
        samples[offset + 8] = (if (historical) { if (phase == 0) 0 else 2 } else phase).toDouble()
    }
}

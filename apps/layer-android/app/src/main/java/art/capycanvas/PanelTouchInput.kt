package art.capycanvas

import android.os.SystemClock
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.pointer.*
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONArray

internal data class PanelTouchTarget(val surface: Long, val row: Long? = null) {
    companion object {
        private val surfaces = AtomicLong()
        fun nextSurface() = surfaces.incrementAndGet()
        fun color() = PanelTouchTarget(nextSurface())
    }
}

internal class PanelTouches(private val send: (PanelTouchTarget, PointerId, String, Offset, Long) -> Unit) {
    constructor(host: CanvasHost) : this({ target, id, phase, point, time ->
        val event = obj("type" to if (target.row == null) "color_touch" else "layer_touch", "surface" to target.surface, "id" to id.value,
            "phase" to phase, "position" to JSONArray().put(point.x).put(point.y), "time_ns" to time * 1_000_000L)
        target.row?.let { event.put("row", it) }
        host.input(event)
    })
    private class Contact(val target: PanelTouchTarget, var position: Offset)
    private val contacts = mutableMapOf<PointerId, Contact>()
    private var claimed = false

    fun route(change: PointerInputChange, point: Offset, target: (Offset) -> PanelTouchTarget?): Boolean {
        if (change.type != PointerType.Touch) return false
        val valid = point.x.isFinite() && point.y.isFinite()
        val down = change.changedToDownIgnoreConsumed()
        val contact = if (down) {
            if (!valid || change.id in contacts) return false
            Contact(target(point) ?: return false, point).also { contacts[change.id] = it }
        } else contacts[change.id] ?: return false
        if (valid) contact.position = point else if (change.pressed) return false
        val phase = when { down -> "down"; change.pressed -> "move"; change.isConsumed -> "cancel"; else -> "up" }
        send(contact.target, change.id, phase, contact.position, change.uptimeMillis)
        if (!change.pressed) contacts.remove(change.id)
        return true
    }

    fun dispatch(changes: List<PointerInputChange>, offset: Offset, target: (Offset) -> PanelTouchTarget?, onClaim: () -> Unit) {
        for (change in changes) if (route(change, change.position + offset, target)) {
            if (claimed) change.consume()
            else if (contacts.size >= 2) {
                claimed = true; onClaim()
                changes.forEach { if (it.id in contacts) it.consume() }
            }
        }
        if (contacts.size == 0) claimed = false
    }
    fun cancel(now: Long = SystemClock.uptimeMillis()) {
        contacts.forEach { (id, contact) -> send(contact.target, id, "cancel", contact.position, now) }
        contacts.clear(); claimed = false
    }
}

internal suspend fun AwaitPointerEventScope.collectPanelTouches(touches: PanelTouches,
    origin: () -> Offset = { Offset.Zero }, target: (Offset) -> PanelTouchTarget?, onClaim: () -> Unit) {
    var event = currentEvent
    while (true) {
        val offset = origin()
        touches.dispatch(event.changes, offset, target, onClaim)
        if (event.changes.none { it.pressed }) return
        event = awaitPointerEvent(PointerEventPass.Initial)
    }
}

internal class ColorTouchClaim { var claimed = false }
private val colorWheelTarget = obj("kind" to "color_wheel")

@Composable internal fun Modifier.colorHistoryInput(host: CanvasHost, claim: ColorTouchClaim, owns: (Offset) -> Boolean): Modifier {
    val dock = LocalDock.current
    val surface = remember { PanelTouchTarget.color() }
    val inside by rememberUpdatedState(owns)
    return (if (dock != null) contextAnchor(dock, colorWheelTarget) else this).edgeControl().pointerInput(host, surface, dock) {
        awaitEachGesture {
            val first = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            if (first.isConsumed || !inside(first.position)) return@awaitEachGesture
            if (currentEvent.buttons.isSecondaryPressed) {
                if (dock == null) return@awaitEachGesture
                first.consume()
                dock.context(colorWheelTarget)
                return@awaitEachGesture
            }
            if (first.type == PointerType.Mouse && !currentEvent.buttons.isPrimaryPressed) return@awaitEachGesture
            fun contact(phase: String) = host.dispatch(obj("type" to "color_contact", "phase" to phase))
            val touches = PanelTouches(host)
            var open = true
            claim.claimed = false
            contact("down")
            try {
                collectPanelTouches(touches, target = { if (inside(it)) surface else null }) {
                    claim.claimed = true
                }
                awaitPointerEvent(PointerEventPass.Final)
                open = false
                contact("up")
            } finally {
                touches.cancel()
                if (open) contact("up")
            }
        }
    }
}

internal fun Modifier.layerTouchInput(host: CanvasHost, surface: Long, epoch: Long,
    origin: () -> Offset, rows: Map<Long, Rect>, claim: () -> Unit): Modifier = pointerInput(host, surface, epoch) {
    awaitEachGesture {
        val first = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        if (first.type != PointerType.Touch) return@awaitEachGesture
        fun row(point: Offset) = rows.entries.firstOrNull { it.value.contains(point) }?.let { PanelTouchTarget(surface, it.key) }
        val touches = PanelTouches(host)
        try { collectPanelTouches(touches, origin = origin, target = ::row, onClaim = claim) }
        finally { touches.cancel() }
    }
}

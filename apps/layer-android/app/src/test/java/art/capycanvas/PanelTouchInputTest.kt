package art.capycanvas

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.PointerType
import org.junit.Assert.*
import org.junit.Test

class PanelTouchInputTest {
    @Test fun rowAndBubbleReceiptsKeepOriginalTargetsNativeTimeAndLastValidPoints() {
        data class Receipt(val target: PanelTouchTarget, val id: PointerId, val phase: String, val point: Offset, val time: Long)
        val log = mutableListOf<Receipt>()
        val touches = PanelTouches { target, id, phase, point, time -> log += Receipt(target,id,phase,point,time) }
        val row = PanelTouchTarget(17, 5)
        val bubble = PanelTouchTarget.color()
        fun route(id: Long, ms: Long, down: Boolean, active: Boolean, point: Offset, target: PanelTouchTarget?, consumed: Boolean = false) {
            val change = PointerInputChange(PointerId(id), ms, point, active, ms-1, Offset.Zero, !down, consumed, PointerType.Touch)
            touches.route(change, point) { target }
        }
        val a = Offset(10f, 20f); val b = Offset(42f, 60f)
        route(1, 100, true, true, a, row)
        route(2, 102, true, true, b, bubble)
        route(3, 104, true, true, a, null)
        route(3, 105, false, true, a, row)
        route(1, 107, false, true, b, bubble)
        route(1, 109, false, false, Offset.Unspecified, bubble, consumed = true)
        touches.cancel(112)
        assertEquals(listOf(Receipt(row,PointerId(1),"down",a,100), Receipt(bubble,PointerId(2),"down",b,102),
            Receipt(row,PointerId(1),"move",b,107), Receipt(row,PointerId(1),"cancel",b,109),
            Receipt(bubble,PointerId(2),"cancel",b,112)), log)
        route(1, 120, false, true, b, row)
        assertEquals(5, log.size)
    }

    @Test fun simultaneousDownClaimsOnlyAdmittedFingersAndLeavesSiblingControlAvailable() {
        val receipts = mutableListOf<Pair<PointerId,String>>()
        val touches = PanelTouches { _, id, phase, _, _ -> receipts += id to phase }
        val wheel = PanelTouchTarget.color()
        fun down(id: Long, x: Float) = PointerInputChange(PointerId(id), 100, Offset(x,0f), true, 98, Offset.Zero, false, false, PointerType.Touch)
        val first = down(1, 2f); val outside = down(2, 90f); val second = down(3, 17f)
        var claims = 0
        touches.dispatch(listOf(first, outside, second), Offset.Zero, { point -> wheel.takeIf { point.x < 40 } }) { claims++ }
        assertEquals(1, claims)
        assertTrue(first.isConsumed && second.isConsumed)
        assertFalse(outside.isConsumed)
        assertEquals(listOf(PointerId(1) to "down", PointerId(3) to "down"), receipts)
    }
}

package art.capycanvas.ctk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CtkShellHdrHostTest {
    @Test
    fun gateChecksSdkHdr10RatioAvailabilityAndApi36HighestRatio() {
        assertFalse(shouldHostHdrCanvas(34, intArrayOf(2), true, 4f))
        assertTrue(shouldHostHdrCanvas(35, intArrayOf(1, 2), true, 0f))
        assertTrue(shouldHostHdrCanvas(35, intArrayOf(4), true, 1f))
        assertFalse(shouldHostHdrCanvas(35, intArrayOf(2), false, 4f))
        assertFalse(shouldHostHdrCanvas(35, intArrayOf(1, 3), true, 4f))
        assertFalse(shouldHostHdrCanvas(36, intArrayOf(2), true, 1f))
        assertFalse(shouldHostHdrCanvas(36, intArrayOf(2), true, Float.NaN))
        assertFalse(shouldHostHdrCanvas(36, intArrayOf(2), true, 0f))
        assertTrue(shouldHostHdrCanvas(36, intArrayOf(2), true, 1.5f))
        assertTrue(shouldHostHdrCanvas(37, intArrayOf(4), true, 8f))
    }

    @Test
    fun hostedResizeHoldsPlacementUntilConfirmedAndHandlesReturnToOldSize() {
        val resize = HostedCanvasResize()
        resize.onInitialRequest(1080, 2400)
        assertEquals(ResizeStep(relayout = false, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 2400))

        assertTrue(resize.onSurfaceChanged(1080, 2400))
        assertEquals(ResizeStep(relayout = false, ready = true, retryInvalidate = false), resize.preparePlacement(1080, 2400))

        assertEquals(ResizeStep(relayout = true, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 1200))
        assertEquals(ResizeStep(relayout = false, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 1200))

        assertEquals(ResizeStep(relayout = true, ready = false, retryInvalidate = true), resize.preparePlacement(1080, 2400))
        assertEquals(ResizeStep(relayout = false, ready = true, retryInvalidate = false), resize.preparePlacement(1080, 2400))

        assertEquals(ResizeStep(relayout = true, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 1200))
        assertEquals(ResizeStep(relayout = true, ready = false, retryInvalidate = true), resize.preparePlacement(1080, 2400))
        assertFalse(resize.onSurfaceChanged(1080, 1200))
        assertEquals(ResizeStep(relayout = false, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 2400))
        assertTrue(resize.onSurfaceChanged(1080, 2400))
        assertEquals(ResizeStep(relayout = false, ready = true, retryInvalidate = false), resize.preparePlacement(1080, 2400))

        resize.onSurfaceLost()
        assertEquals(ResizeStep(relayout = false, ready = false, retryInvalidate = false), resize.preparePlacement(1080, 2400))
        assertTrue(resize.onSurfaceChanged(1080, 2400))
        assertEquals(ResizeStep(relayout = false, ready = true, retryInvalidate = false), resize.preparePlacement(1080, 2400))
    }

    @Test
    fun ratioBindingUnregistersOnReplacementAndIgnoresStaleCallbacks() {
        class FakeDisplay(val id: Int)
        val callbacks = mutableMapOf<Int, (FakeDisplay) -> Unit>()
        var registered = 0
        var unregistered = 0
        val delivered = mutableListOf<Pair<Int, Int>>()
        val binding = HdrRatioBinding<FakeDisplay, Int>()
        val d0 = FakeDisplay(0)
        val d1 = FakeDisplay(1)

        val reg: (FakeDisplay, (FakeDisplay) -> Unit) -> Int = { _, cb ->
            val id = ++registered
            callbacks[id] = cb
            id
        }
        val unreg: (FakeDisplay, Int) -> Unit = { _, _ -> unregistered++ }

        binding.bind(1, 0, d0, reg, unreg) { p, d -> delivered += p to d }
        binding.bind(1, 0, d0, reg, unreg) { p, d -> delivered += p to d }
        assertEquals(1, registered)
        assertEquals(0, unregistered)
        assertTrue(binding.isBoundTo(1, 0))

        val staleCb1 = callbacks[1]!!
        staleCb1(d0)
        assertEquals(listOf(1 to 0), delivered)

        binding.bind(2, 0, d0, reg, unreg) { p, d -> delivered += p to d }
        assertEquals(2, registered)
        assertEquals(1, unregistered)
        assertTrue(binding.isBoundTo(2, 0))

        staleCb1(d0)
        assertEquals(listOf(1 to 0), delivered)

        val cb2 = callbacks[2]!!
        binding.bind(2, 1, d1, reg, unreg) { p, d -> delivered += p to d }
        assertEquals(3, registered)
        assertEquals(2, unregistered)
        cb2(d0)
        callbacks[3]!!(d1)
        assertEquals(listOf(1 to 0, 2 to 1), delivered)

        binding.unbindIfPresence(1, unreg)
        assertEquals(2, unregistered)
        binding.unbindIfPresence(2, unreg)
        assertEquals(3, unregistered)
        assertFalse(binding.isBoundTo(2, 1))
        callbacks[3]!!(d1)
        assertEquals(listOf(1 to 0, 2 to 1), delivered)
    }
}

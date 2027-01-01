package art.capycanvas.ctk

import java.lang.reflect.Modifier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CtkShellAdjustmentBoundsTest {
    private val applied = mutableListOf<AdjustmentBounds?>()
    private val store = MainAdjustmentBoundsStore { applied.add(it) }
    private val resting = intArrayOf(10, 20, 50, 80)
    private val moved = intArrayOf(100, 20, 140, 80)
    private var samples = 0L

    private fun bind(presence: Int): ArrayDeque<Runnable> {
        val posted = ArrayDeque<Runnable>()
        store.bind(presence) { posted.addLast(it) }
        return posted
    }

    private fun offer(generation: Long, coords: IntArray): AdjustmentBounds {
        samples += 1
        return AdjustmentBounds(generation, generation, samples, coords.copyOf()).also(store::offer)
    }

    @Test
    fun coalescesABAHandlesGenerationsStaleClosuresLateClearReplacementAndReattachment() {
        val first = bind(1)
        store.publish(1, 1L)
        offer(1L, resting)
        offer(1L, moved)
        val a = offer(1L, resting)
        assertEquals("offers before the flush share one post", 1, first.size)
        first.removeFirst().run()
        assertEquals(listOf<AdjustmentBounds?>(a), applied)
        assertEquals(a, store.currentBounds())

        offer(1L, moved)
        offer(1L, resting)
        assertEquals(1, first.size)
        first.removeFirst().run()
        assertEquals("A to B and back to A changes nothing", listOf<AdjustmentBounds?>(a), applied)

        offer(1L, moved)
        val second = bind(2)
        assertNull(store.currentBounds())
        assertEquals(listOf(a, null), applied)
        store.publish(2, 9L)
        val c = offer(9L, moved)
        first.removeFirst().run()
        assertNull("a runnable of the old view leaves the new one alone", store.currentBounds())
        offer(9L, moved)
        assertEquals("the old runnable must not reset the new schedule", 1, second.size)
        second.removeFirst().run()
        assertTrue(store.currentBounds()!!.samePixels(c))

        store.clear(1)
        store.publish(1, 10L)
        assertTrue("a late clear of the old view is ignored", store.currentBounds()!!.samePixels(c))

        store.clear(2)
        store.clear(2)
        assertNull(store.currentBounds())
        assertEquals("clearing twice reports once", 4, applied.size)
        assertNull(applied.last())

        store.publish(2, 11L)
        val reattached = offer(11L, moved)
        second.removeFirst().run()
        assertEquals(reattached, store.currentBounds())
    }

    @Test
    fun boundsOfAnEarlierGenerationAreNeverShownForTheNewView() {
        bind(1)
        store.publish(1, 7L)
        val posted = bind(2)
        offer(7L, resting)
        posted.removeFirst().run()
        assertNull(store.currentBounds())

        offer(7L, resting)
        store.publish(2, 8L)
        posted.removeFirst().run()
        assertNull(store.currentBounds())

        offer(7L, resting)
        posted.removeFirst().run()
        assertNull(store.currentBounds())
        assertTrue(applied.isEmpty())
    }

    @Test
    fun metricsUpdatesHideOldPixelsAndKeepAnOfferThatArrivedBeforeTheSampleReturned() {
        val posted = bind(1)
        store.publish(1, 1L)
        val first = offer(1L, resting)
        posted.removeFirst().run()

        val early = offer(2L, resting)
        assertEquals(first, store.currentBounds())
        store.publish(1, 2L)
        assertNull("old pixels are hidden before the post runs", store.currentBounds())
        posted.removeFirst().run()
        assertEquals(early, store.currentBounds())
        assertEquals(listOf(first, null, early), applied)

        store.publish(1, 3L)
        assertNull(store.currentBounds())
        val late = offer(3L, resting)
        posted.removeFirst().run()
        assertEquals(late, store.currentBounds())
    }

    @Test
    fun revokedOrFailedPlacementsStayEmptyUntilTheNextCommit() {
        val posted = bind(1)
        store.publish(1, 1L)
        offer(1L, resting)
        posted.removeFirst().run()

        store.publish(1, 0L)
        assertNull("zero maximum bounds revoke the view", store.currentBounds())
        store.publish(1, 0L)
        assertEquals(2, applied.size)

        offer(3L, resting)
        posted.removeFirst().run()
        assertNull("a placement that failed to commit never publishes", store.currentBounds())

        store.clear(1)
        val committed = offer(4L, resting)
        store.publish(1, 4L)
        posted.removeFirst().run()
        assertEquals(committed, store.currentBounds())
    }

    @Test
    fun setAdjustmentBoundsMatchesJniSignature() {
        val method = CtkShell::class.java.getDeclaredMethod(
            "setAdjustmentBounds",
            Long::class.javaPrimitiveType,
            Long::class.javaPrimitiveType,
            Long::class.javaPrimitiveType,
            IntArray::class.java,
        )
        assertTrue(Modifier.isPublic(method.modifiers))
        assertTrue(Modifier.isStatic(method.modifiers))
        assertEquals(Void.TYPE, method.returnType)
    }
}

package art.capycanvas.ctk

import android.view.MotionEvent
import java.lang.reflect.Modifier
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CtkShellMotionJoinTest {
    private val posted = ArrayDeque<Runnable>()
    private val flushes = mutableListOf<Boolean>()
    private var waiting = false
    private var drains = 0
    private val join = MotionJoin(
        postAtFront = { posted.addLast(it) },
        cancelPost = { posted.remove(it) },
        flush = { discard ->
            flushes.add(discard)
            waiting
        },
        onDrained = { drains++ },
    )

    @Test
    fun onePostServesEveryMotionUntilNothingWaits() {
        join.attach()
        repeat(3) { join.motionJoined() }
        assertEquals(1, posted.size)

        waiting = true
        posted.removeFirst().run()
        join.motionJoined()
        assertEquals("the second call is already posted", 1, posted.size)

        waiting = false
        posted.removeFirst().run()
        assertTrue(posted.isEmpty() && join.drained)
        assertEquals(listOf(false, false), flushes)
        assertEquals(1, drains)

        join.motionJoined()
        assertEquals(1, posted.size)
    }

    @Test
    fun detachingCancelsThePostAndDiscardsOnce() {
        join.detach()
        assertTrue("without a panel nothing is posted or discarded", posted.isEmpty() && flushes.isEmpty())

        join.attach()
        join.motionJoined()
        join.detach()
        join.detach()
        assertFalse(join.attached)
        assertTrue(posted.isEmpty())
        assertEquals(listOf(true), flushes)

        join.attach()
        join.motionJoined()
        assertEquals(1, posted.size)
    }

    @Test
    fun motionSignaturesMatchJni() {
        val int = Int::class.javaPrimitiveType
        val boolean = Boolean::class.javaPrimitiveType
        val motion = CtkShell::class.java.getDeclaredMethod("nativeMotion", int, boolean, MotionEvent::class.java, int, boolean, boolean, int)
        assertTrue(Modifier.isStatic(motion.modifiers))
        assertEquals(Void.TYPE, motion.returnType)

        val flush = CtkShell::class.java.getDeclaredMethod("nativeFlushMotion", int, boolean)
        assertTrue(Modifier.isStatic(flush.modifiers))
        assertEquals(boolean, flush.returnType)
    }
}

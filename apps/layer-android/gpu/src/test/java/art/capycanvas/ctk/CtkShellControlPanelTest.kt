package art.capycanvas.ctk

import android.view.MotionEvent
import java.lang.reflect.Modifier
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CtkShellControlPanelTest {
    @Test
    fun bothOffsetsAndHistoryInvertExactlyAndClipToVisibleViews() {
        val mainOrigin = intArrayOf(100, 200)
        val panelOrigin = intArrayOf(60, 150)
        val surfaceOrigin = intArrayOf(12, 24)
        val mainVis = intArrayOf(0, 0, 400, 600)
        val panelVis = intArrayOf(20, 40, 420, 620)

        val mainRects = intArrayOf(
            -10, 10, 50, 90,
            350, 550, 450, 650,
            500, 10, 550, 80,
        )
        val panelViewRects = projectPanelRects(mainRects, mainOrigin, panelOrigin, mainVis, panelVis)
        assertArrayEquals(intArrayOf(40, 60, 90, 140, 390, 600, 420, 620), panelViewRects)

        val surfaceRects = offsetRects(panelViewRects, surfaceOrigin[0], surfaceOrigin[1])
        assertArrayEquals(intArrayOf(52, 84, 102, 164, 402, 624, 432, 644), surfaceRects)

        val delta = panelMotionOffset(panelOrigin, mainOrigin)
        assertEquals(-40f, delta[0], 0f)
        assertEquals(-50f, delta[1], 0f)

        val panelHistory = arrayOf(
            floatArrayOf(55f, 80f),
            floatArrayOf(60f, 95f),
            floatArrayOf(65f, 110f),
        )
        val expectedMain = arrayOf(
            floatArrayOf(15f, 30f),
            floatArrayOf(20f, 45f),
            floatArrayOf(25f, 60f),
        )
        for (i in panelHistory.indices) {
            val mainX = panelHistory[i][0] + delta[0]
            val mainY = panelHistory[i][1] + delta[1]
            assertEquals(expectedMain[i][0], mainX, 0f)
            assertEquals(expectedMain[i][1], mainY, 0f)
            assertTrue(mainX >= 0f && mainX <= 50f && mainY >= 10f && mainY <= 90f)
        }
    }

    private val regions = mutableListOf<Pair<String, List<Int>>>()
    private val exclusions = mutableListOf<List<Int>>()
    private val projection = PanelProjection<String>(
        applyRegion = { surface, coords -> regions += surface to coords.toList() },
        applyExclusions = { exclusions += it.toList() },
    )
    private val placement = PanelPlacement().apply {
        intArrayOf(0, 50).copyInto(mainOrigin)
        intArrayOf(0, 0, 600, 900).copyInto(mainVisible)
        intArrayOf(0, 0, 600, 950).copyInto(panelVisible)
    }

    private fun bounds(vararg coords: Int) = AdjustmentBounds(5L, 5L, 5L, coords)

    @Test
    fun overlappingRectsAndBackExclusionsReachTheSurfaceAndReturnWithoutANewFrame() {
        val none = IntArray(0)
        projection.update("first", null, none, placement)
        assertTrue(projection.applied)
        assertEquals("an empty region is applied before anything else", listOf("first" to emptyList<Int>()), regions)
        regions.clear()
        exclusions.clear()

        val sliders = bounds(0, 100, 56, 300, 20, 200, 90, 360)
        val mainExclusions = intArrayOf(0, 80, 48, 260, 540, 100, 600, 300)
        val onPanel = listOf(0, 150, 56, 350, 20, 250, 90, 410)
        val backOnPanel = listOf(0, 150, 48, 310, 20, 250, 48, 310)
        projection.update("first", sliders, mainExclusions, placement)
        assertEquals(listOf("first" to onPanel), regions)
        assertEquals(listOf(backOnPanel), exclusions)

        projection.update("first", null, mainExclusions, placement)
        projection.update("first", sliders, mainExclusions, placement)
        assertEquals(listOf("first" to onPanel, "first" to emptyList(), "first" to onPanel), regions)
        assertEquals(listOf(backOnPanel, emptyList(), backOnPanel), exclusions)

        intArrayOf(12, 24).copyInto(placement.panelInSurface)
        projection.update("first", sliders, mainExclusions, placement)
        assertEquals("first" to listOf(12, 174, 68, 374, 32, 274, 102, 434), regions.last())
        assertEquals("exclusions stay in view pixels", backOnPanel, exclusions.last())
    }

    @Test
    fun equalInputIsNotProjectedAgainAndEveryChangedInputIs() {
        val coords = intArrayOf(10, 20, 60, 200)
        val sliders = bounds(*coords)
        val shown = AdjustmentBounds(5L, 5L, 5L, coords)
        projection.update("first", shown, IntArray(0), placement)
        coords[0] = 30
        projection.update("first", shown, IntArray(0), placement)
        assertEquals("the second pre-draw callback skips before clipping", 1, regions.size)
        assertEquals(1, exclusions.size)

        projection.update("first", sliders, IntArray(0), placement)
        assertEquals("equal pixels from a new sample are not sent again", 1, regions.size)
        projection.update("first", sliders, intArrayOf(0, 0, 40, 400), placement)
        assertEquals("a change of the exclusions alone reaches the panel", listOf(10, 70, 40, 250), exclusions.last())
        assertEquals(1, regions.size)
        projection.update("second", sliders, intArrayOf(0, 0, 40, 400), placement)
        assertEquals("identical pixels still belong on a new surface", listOf("first", "second"), regions.map { it.first })

        for (input in listOf(placement.mainOrigin, placement.panelOrigin, placement.panelVisible, placement.mainVisible, placement.panelInSurface)) {
            val applied = regions.size
            input[1] += 100
            projection.update("second", sliders, IntArray(0), placement)
            assertEquals(applied + 1, regions.size)
            projection.update("second", sliders, IntArray(0), placement)
            assertEquals(applied + 1, regions.size)
        }
    }

    @Test
    fun aRegionThatFailedToApplyIsNotRemembered() {
        var fails = true
        val applied = mutableListOf<List<Int>>()
        val failing = PanelProjection<String>(
            applyRegion = { _, coords ->
                if (fails) throw IllegalStateException("no surface")
                applied += coords.toList()
            },
            applyExclusions = {},
        )
        val sliders = bounds(10, 20, 60, 200)
        assertEquals("no surface", runCatching { failing.update("first", sliders, IntArray(0), placement) }.exceptionOrNull()?.message)
        assertFalse(failing.applied)
        fails = false
        failing.update("first", sliders, IntArray(0), placement)
        assertEquals(listOf(listOf(10, 70, 60, 250)), applied)
    }

    private val posted = ArrayDeque<Runnable>()
    private val staged = ArrayDeque<String>()
    private val reached = mutableListOf<String>()
    private val removed = mutableListOf<String>()
    private var frozen = 0
    private var added = 0
    private var addFails = false
    private val control = ControlPanel<String>(
        postAtFront = { posted.addFirst(it) },
        cancelPost = { posted.remove(it) },
        flush = { discard ->
            if (discard) staged.clear() else repeat(frozen) { reached += staged.removeFirst() }
            frozen = staged.size
            staged.isNotEmpty()
        },
        add = {
            if (addFails) throw IllegalStateException("bad token")
            "panel ${++added}"
        },
        remove = { removed += it },
    )

    private fun openPanel(): String {
        control.explore(false)
        val panel = control.panel!!
        control.open(panel) {
            assertTrue("both views are joined before the panel accepts touches", control.join.attached)
        }
        return panel
    }

    private fun deliver(name: String) {
        if (!control.join.attached) {
            reached += name
            return
        }
        staged.addLast(name)
        control.join.motionJoined()
    }

    private fun touch(panel: String, action: Int, name: String, device: Int = 1, buttons: Int = 0): Boolean =
        control.receive(panel, device, action, buttons) { deliver(name) }

    private fun disconnectQueue() {
        staged.clear()
        frozen = 0
    }

    private fun runPosts() {
        while (posted.isNotEmpty()) posted.removeFirst().run()
    }

    private fun fail() = control.attempt { throw IllegalStateException("surface lost") }

    private fun assertRemovedOnceAndDirectAgain(panel: String) {
        assertEquals(listOf(panel), removed)
        assertNull(control.panel)
        assertFalse(control.join.attached)
        reached.clear()
        deliver("next stroke")
        assertEquals(listOf("next stroke"), reached)
        assertTrue(posted.isEmpty())
    }

    @Test
    fun aPanelThatCannotBeAddedOrEmptiedLeavesTheMainWindowDirect() {
        addFails = true
        control.explore(false)
        assertNull(control.panel)
        addFails = false
        control.explore(false)
        assertNull("a failed window is not tried again", control.panel)
        assertTrue(removed.isEmpty())
        deliver("stroke")
        assertEquals(listOf("stroke"), reached)
    }

    @Test
    fun aFailedFirstEmptyRegionRemovesThePanelBeforeItIsOpened() {
        control.explore(false)
        val panel = control.panel!!
        fail()
        control.open(panel) { throw AssertionError("a removed panel never accepts touches") }
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun aFailureDuringATwoFingerDragWaitsForTheFinalUpToLeaveTheQueue() {
        val panel = openPanel()
        touch(panel, MotionEvent.ACTION_DOWN, "down")
        touch(panel, MotionEvent.ACTION_POINTER_DOWN, "second down")
        fail()
        var applied = false
        control.attempt { applied = true }
        assertFalse("no region is applied after a failure", applied)
        touch(panel, MotionEvent.ACTION_POINTER_UP, "second up")
        runPosts()
        assertTrue(removed.isEmpty())

        touch(panel, MotionEvent.ACTION_UP, "up")
        assertEquals(listOf("up"), staged)
        posted.removeFirst().run()
        assertTrue("the final Up is still staged", removed.isEmpty() && "up" in staged)
        runPosts()
        assertEquals(listOf("down", "second down", "second up", "up"), reached)
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun aQueueDisconnectedWithTheLastUpStillLetsThePanelGo() {
        val panel = openPanel()
        touch(panel, MotionEvent.ACTION_DOWN, "down")
        runPosts()
        fail()
        touch(panel, MotionEvent.ACTION_UP, "up")
        disconnectQueue()
        assertTrue(removed.isEmpty())
        runPosts()
        assertEquals(listOf("down"), reached)
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun aNewPressDuringAFailureIsCompletedFirst() {
        val panel = openPanel()
        touch(panel, MotionEvent.ACTION_DOWN, "down")
        fail()
        touch(panel, MotionEvent.ACTION_UP, "up")
        touch(panel, MotionEvent.ACTION_DOWN, "next down")
        runPosts()
        assertTrue(removed.isEmpty())
        touch(panel, MotionEvent.ACTION_CANCEL, "next cancel")
        runPosts()
        assertEquals(listOf("down", "up", "next down", "next cancel"), reached)
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun hoverTouchAndHeldButtonsOfEachDeviceKeepTheirOwnStreamOpen() {
        val panel = openPanel()
        val (finger, pen, mouse) = listOf(1, 2, 3)
        touch(panel, MotionEvent.ACTION_DOWN, "finger down", finger)
        touch(panel, MotionEvent.ACTION_HOVER_ENTER, "pen enter", pen)
        fail()
        touch(panel, MotionEvent.ACTION_HOVER_EXIT, "pen exit", pen)
        runPosts()
        assertTrue("a hover never ends a held touch", removed.isEmpty())

        touch(panel, MotionEvent.ACTION_HOVER_MOVE, "pen back", pen)
        touch(panel, MotionEvent.ACTION_UP, "finger up", finger)
        runPosts()
        assertTrue("the hover is still open", removed.isEmpty())

        touch(panel, MotionEvent.ACTION_BUTTON_PRESS, "press", mouse, MotionEvent.BUTTON_SECONDARY)
        touch(panel, MotionEvent.ACTION_HOVER_EXIT, "pen leaves for the main window", pen, MotionEvent.BUTTON_STYLUS_PRIMARY)
        deliver("pen enters the main window")
        runPosts()
        assertTrue("a held button is still open", removed.isEmpty())

        touch(panel, MotionEvent.ACTION_BUTTON_RELEASE, "release", mouse)
        assertTrue(removed.isEmpty())
        runPosts()
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun touchExplorationEndsTheJoinWhenIdleAndTurningItOffBringsThePanelBack() {
        control.explore(true)
        assertNull("no panel while exploration is on at launch", control.panel)
        val first = openPanel()
        assertTrue(control.accepting)
        control.explore(true)
        assertTrue("an idle panel needs no extra post", posted.isEmpty())
        assertRemovedOnceAndDirectAgain(first)

        val second = openPanel()
        touch(second, MotionEvent.ACTION_DOWN, "down")
        control.explore(true)
        assertFalse(control.accepting)
        runPosts()
        assertTrue("the finger that is down finishes on the panel", control.join.attached)
        control.explore(false)
        assertTrue(control.accepting)
        assertEquals("the window that is still there is used again", second, control.panel)
        control.explore(true)
        touch(second, MotionEvent.ACTION_UP, "up")
        runPosts()
        assertEquals(listOf(first, second), removed)
        assertEquals("up", reached.last())
    }

    @Test
    fun detachingTheViewDiscardsWaitingInputAndIgnoresStaleCallbacks() {
        val panel = openPanel()
        touch(panel, MotionEvent.ACTION_DOWN, "down")
        val stale = posted.first()
        control.retire()
        control.retire()
        assertEquals(listOf(panel), removed)
        assertTrue(posted.isEmpty() && staged.isEmpty() && reached.isEmpty())

        staged.addLast("motion of the next view")
        stale.run()
        assertEquals("a stale runnable freezes nothing", 0, frozen)
        staged.clear()
        assertFalse(touch(panel, MotionEvent.ACTION_UP, "late up"))
        assertTrue(reached.isEmpty())
        assertRemovedOnceAndDirectAgain(panel)
    }

    @Test
    fun apiGateAndSampleSignaturesStayAligned() {
        for (sdk in 31..34) assertFalse(controlPanelSupported(sdk))
        for (sdk in 35..37) assertTrue(controlPanelSupported(sdk))

        val int = Int::class.javaPrimitiveType
        val boolean = Boolean::class.javaPrimitiveType
        val sample = CtkShell::class.java.getDeclaredMethod("nativeSample", int, IntArray::class.java, FloatArray::class.java, boolean)
        assertTrue(Modifier.isStatic(sample.modifiers))
        assertEquals(LongArray::class.java, sample.returnType)

        val commit = CtkShell::class.java.getDeclaredMethod("nativeCommitPlacement", int, Long::class.javaPrimitiveType, boolean)
        assertTrue(Modifier.isStatic(commit.modifiers))
        assertEquals(boolean, commit.returnType)

        val exclusions = CtkShell::class.java.getDeclaredMethod("setSystemGestureExclusions", IntArray::class.java)
        assertTrue(Modifier.isPublic(exclusions.modifiers) && Modifier.isStatic(exclusions.modifiers))
    }
}

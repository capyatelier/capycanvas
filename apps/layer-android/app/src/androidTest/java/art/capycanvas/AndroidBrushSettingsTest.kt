package art.capycanvas

import android.os.SystemClock
import android.view.MotionEvent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import kotlin.math.abs
import kotlin.math.roundToInt

@RunWith(AndroidJUnit4::class)
class AndroidBrushSettingsTest {
    @get:Rule val capy = CapyDeviceRule()

    private fun screenRect(pair: Pair<ViewRootForTest, SemanticsNode>): Rect {
        val loc = IntArray(2)
        if (android.os.Looper.myLooper() == android.os.Looper.getMainLooper()) {
            pair.first.view.getLocationOnScreen(loc)
        } else {
            instrumentation.runOnMainSync { pair.first.view.getLocationOnScreen(loc) }
        }
        return pair.second.boundsInRoot.translate(Offset(loc[0].toFloat(), loc[1].toFloat()))
    }

    private fun inject(event: MotionEvent) {
        try {
            assertTrue(instrumentation.uiAutomation.injectInputEvent(event, true))
        } finally {
            event.recycle()
        }
    }

    private fun tapScreen(point: Offset) {
        val downAt = SystemClock.uptimeMillis()
        inject(motion(MotionEvent.TOOL_TYPE_FINGER, MotionEvent.ACTION_DOWN, point, downAt))
        SystemClock.sleep(30)
        inject(motion(MotionEvent.TOOL_TYPE_FINGER, MotionEvent.ACTION_UP, point, downAt))
        instrumentation.waitForIdleSync()
    }

    private fun dragScreen(from: Offset, to: Offset, steps: Int = 10, tool: Int = MotionEvent.TOOL_TYPE_FINGER) {
        val downAt = SystemClock.uptimeMillis()
        inject(motion(tool, MotionEvent.ACTION_DOWN, from, downAt))
        for (i in 1..steps) {
            val t = i.toFloat() / steps
            SystemClock.sleep(16)
            inject(
                motion(tool, MotionEvent.ACTION_MOVE, Offset(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t), downAt)
            )
        }
        SystemClock.sleep(16)
        inject(motion(tool, MotionEvent.ACTION_UP, to, downAt))
        instrumentation.waitForIdleSync()
    }

    private fun dragWindow(activity: MainActivity, from: Offset, to: Offset, steps: Int = 10, tool: Int = MotionEvent.TOOL_TYPE_STYLUS) {
        val loc = IntArray(2)
        instrumentation.runOnMainSync { activity.window.decorView.getLocationOnScreen(loc) }
        val offset = Offset(loc[0].toFloat(), loc[1].toFloat())
        val downAt = SystemClock.uptimeMillis()
        fun send(action: Int, pt: Offset) {
            val ev = motion(tool, action, pt - offset, downAt)
            try {
                instrumentation.runOnMainSync { activity.dispatchTouchEvent(ev) }
            } finally {
                ev.recycle()
            }
        }
        send(MotionEvent.ACTION_DOWN, from)
        for (i in 1..steps) {
            val t = i.toFloat() / steps
            SystemClock.sleep(16)
            send(MotionEvent.ACTION_MOVE, Offset(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t))
        }
        SystemClock.sleep(16)
        send(MotionEvent.ACTION_UP, to)
        instrumentation.waitForIdleSync()
    }

    private fun tapTag(host: CanvasHost, tag: String) {
        host.awaitMain("tag $tag exists", 15_000) { findTag(tag) != null }
        val node = checkNotNull(findTag(tag))
        tapScreen(screenRect(node).center)
    }

    private fun headerSlots(density: Float): List<Int> {
        val header = screenRect(checkNotNull(findTag("brush-settings-header")))
        return listOf(
            "brush-settings-titles",
            "brush-settings-type-slot",
            "brush-settings-undo",
            "brush-settings-redo",
            "brush-settings-more",
            "brush-settings-close",
        ).map { tag ->
            val r = screenRect(checkNotNull(findTag(tag)))
            ((r.left - header.left) / density).roundToInt()
        }
    }

    private fun assertSameSlots(actual: List<Int>, expected: List<Int>, label: String) {
        assertEquals(label, expected.size, actual.size)
        for (i in actual.indices) {
            assertTrue("$label: slot $i shifted $actual vs $expected", abs(actual[i] - expected[i]) <= 2)
        }
    }

    private fun padStampDesc(): String? =
        findTag("brush-settings-pad-image")?.second?.config?.getOrNull(SemanticsProperties.ContentDescription)?.firstOrNull()

    private fun awaitCanvasReady(host: CanvasHost) {
        host.awaitReady()
        host.awaitMain(
            "Launch splash released and canvas ready",
            30_000,
            { "splash=${findTag("launch-splash") != null} surface=${host.surfaceReady} brush=${host.snapshot?.optBoolean("brush_ready")}" },
        ) {
            findTag("launch-splash") == null && host.surfaceReady && host.snapshot?.optBoolean("brush_ready") == true
        }
    }

    @Test
    fun tabletBrushSettingsJourney() {
        wakeDevice()
        launchCapy().use { scenario ->
            capy.landscape(scenario)
            val activity = scenario.activity()
            val host = activity.host
            val density = activity.resources.displayMetrics.density
            awaitCanvasReady(host)
            assertNull("tablet journey requires non-phone layout", host.snapshot!!.getJSONObject("layout").objectOrNull("phone"))
            instrumentation.runOnMainSync {
                host.workspaceInput(obj("type" to "switch", "id" to "builtin:workspace:illustrator"))
            }
            host.awaitMain("Paint workspace active", 20_000) {
                host.workspaceManager?.optString("id") == "builtin:workspace:illustrator" &&
                    host.workspaceManager?.optBoolean("busy") == false &&
                    findTag("tool-action-edit_brush") != null
            }
            host.createDrawing(512, 512, paper = "drawing_paper")
            awaitCanvasReady(host)

            for (theme in listOf("light", "dark")) {
                host.drain(obj("type" to "system_theme_changed", "theme" to theme, "accent" to JSONObject.NULL))
                host.drain(obj("type" to "set_theme", "theme" to theme))
                assertEquals(
                    "$theme: default accent matches GTK",
                    "#3584e4",
                    host.snapshot!!.getJSONObject("state").getJSONObject("palette").getString("accent"),
                )
                host.drain(obj("type" to "invoke", "command" to "brush"))
                host.drain(obj("type" to "select_brush", "id" to 8))
                if (host.snapshot!!.getJSONObject("state").optBoolean("brush_changed")) {
                    host.drain(obj("type" to "invoke", "command" to "reset_brush"))
                }
                host.drain(obj("type" to "invoke", "command" to "fit_canvas"))
                host.awaitMain("$theme unchanged tool panel", 10_000) {
                    findTag("tool-action-edit_brush") != null && findTag("tool-action-reset_brush") == null
                }
                assertNull("$theme: unchanged brush hides Edit Brush dot", findTag("tool-action-edit-changed"))

                tapTag(host, "tool-action-edit_brush")
                host.awaitMain("$theme Brush Settings opens and strip renders", 20_000) {
                    findTag("brush-settings-panel") != null && findTag("brush-settings-pad-image") != null
                }

                val panelRect = screenRect(checkNotNull(findTag("brush-settings-panel")))
                val padRect = screenRect(checkNotNull(findTag("brush-settings-pad")))
                val railRect = screenRect(checkNotNull(findTag("brush-settings-rail")))
                assertEquals("$theme: desktop panel width", 560.0, (panelRect.width / density).toDouble(), 3.0)
                assertEquals("$theme: preview strip height", 64.0, (padRect.height / density).toDouble(), 2.0)
                assertEquals("$theme: sidebar width", 176.0, (railRect.width / density).toDouble(), 3.0)
                val tipRowRect = screenRect(checkNotNull(findTag("brush-section-tip")))
                val strokeRowRect = screenRect(checkNotNull(findTag("brush-section-stroke")))
                assertEquals("$theme: sidebar row pitch matches GTK 32 dp", 32.0, ((strokeRowRect.top - tipRowRect.top) / density).toDouble(), 2.0)
                val sizeTop = screenRect(checkNotNull(findTag("brush-row-size"))).top
                val flowTop = screenRect(checkNotNull(findTag("brush-row-flow"))).top
                val shapeTop = screenRect(checkNotNull(findTag("brush-row-tip_shape"))).top
                assertTrue("$theme: Size and Strength lead Tip before Shape", sizeTop < flowTop && flowTop < shapeTop)

                val referenceSlots = headerSlots(density)
                awaitNativeCaptureFrame(activity)
                screenshot("validation/brush-settings/tablet-tip-$theme.png")

                val spacer = screenRect(checkNotNull(findTag("brush-settings-spacer")))
                val beforeLeft = panelRect.left
                val dx = if (beforeLeft / density > 360f) -90f * density else 90f * density
                dragScreen(spacer.center, Offset(spacer.center.x + dx, spacer.center.y + 30f * density))
                host.awaitMain(
                    "$theme: dragging header moves panel",
                    10_000,
                    { "before=$beforeLeft after=${findTag("brush-settings-panel")?.let { screenRect(it).left }}" },
                ) {
                    val afterLeft = findTag("brush-settings-panel")?.let { screenRect(it).left } ?: beforeLeft
                    abs(afterLeft - beforeLeft) > 40f * density
                }
                assertSameSlots(headerSlots(density), referenceSlots, "$theme: drag keeps header slots fixed")

                val revBefore = host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision")
                val padNow = screenRect(checkNotNull(findTag("brush-settings-pad")))
                dragScreen(
                    Offset(padNow.left + padNow.width * 0.25f, padNow.center.y),
                    Offset(padNow.left + padNow.width * 0.75f, padNow.center.y),
                    tool = MotionEvent.TOOL_TYPE_STYLUS,
                )
                SystemClock.sleep(150)
                val revAfterPanel = host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision")
                assertEquals("$theme: stroke starting on panel never paints canvas", revBefore, revAfterPanel)

                val movedPanel = screenRect(checkNotNull(findTag("brush-settings-panel")))
                val workArea = host.snapshot!!.getJSONObject("layout").getJSONObject("work_area")
                val rootLoc = IntArray(2)
                instrumentation.runOnMainSync { checkNotNull(findTag("workspace")).first.view.getLocationOnScreen(rootLoc) }
                val workLeft = rootLoc[0] + workArea.number("x") * density
                val workTop = rootLoc[1] + workArea.number("y") * density
                val workRight = workLeft + workArea.number("width") * density
                val workBottom = workTop + workArea.number("height") * density
                val gapRight = workRight - movedPanel.right
                val gapLeft = movedPanel.left - workLeft
                val gapTop = movedPanel.top - workTop
                val gapBottom = workBottom - movedPanel.bottom
                val (strokeStart, strokeEnd) = when {
                    gapRight >= 90f * density -> {
                        val x = movedPanel.right + minOf(40f * density, gapRight * 0.3f)
                        val y = (workTop + workBottom) * 0.5f
                        Offset(x, y) to Offset(minOf(workRight - 10f * density, x + 40f * density), y + 20f * density)
                    }
                    gapLeft >= 90f * density -> {
                        val x = workLeft + maxOf(16f * density, gapLeft * 0.25f)
                        val y = (workTop + workBottom) * 0.5f
                        Offset(x, y) to Offset(minOf(movedPanel.left - 16f * density, x + 40f * density), y + 20f * density)
                    }
                    gapTop >= 48f * density -> {
                        val y = workTop + gapTop * 0.5f
                        val cx = (workLeft + workRight) * 0.5f
                        Offset(cx - 40f * density, y) to Offset(cx + 40f * density, y)
                    }
                    else -> {
                        val y = movedPanel.bottom + gapBottom * 0.5f
                        val cx = (workLeft + workRight) * 0.5f
                        Offset(cx - 40f * density, y) to Offset(cx + 40f * density, y)
                    }
                }
                dragScreen(strokeStart, strokeEnd, tool = MotionEvent.TOOL_TYPE_STYLUS)
                host.awaitMain(
                    "$theme: painting canvas while open commits stroke",
                    15_000,
                    {
                        val st = host.snapshot!!.getJSONObject("state")
                        "rev=${st.getJSONObject("document_file").getLong("revision")} before=$revBefore moved=$movedPanel start=$strokeStart end=$strokeEnd bsBounds=${host.brushSettingsBounds} tool=${st.getJSONObject("layer_tools").getString("tool")}"
                    },
                ) {
                    host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision") > revBefore
                }

                tapTag(host, "brush-section-stroke")
                host.awaitMain("$theme: Stroke section opens", 10_000) { findTag("brush-row-spacing") != null }
                val stampBeforeSpacing = padStampDesc()
                host.drain(obj("type" to "set_tool_setting", "id" to "spacing", "value" to 0.68))
                host.awaitMain("$theme: Spacing edit marks changes and redraws preview strip", 15_000) {
                    host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")?.optInt("changes") == 1 &&
                        findTag("tool-action-reset_brush") != null &&
                        findTag("tool-action-edit-changed") != null &&
                        findTag("tool-set-changed-8") != null &&
                        padStampDesc() != null && padStampDesc() != stampBeforeSpacing
                }
                assertSameSlots(headerSlots(density), referenceSlots, "$theme: changed badge keeps header slots fixed")
                awaitNativeCaptureFrame(activity)
                screenshot("validation/brush-settings/tablet-changed-$theme.png")

                if (theme == "light") {
                    host.drain(obj("type" to "invoke", "command" to "reset_brush"))
                    tapTag(host, "brush-section-tip")
                    host.awaitMain("Tip section returns", 10_000) { findTag("brush-pen-size") != null }
                    host.drain(obj("type" to "set_tool_setting", "id" to "size@pressure", "value" to 0.40))
                    host.awaitMain("Size pressure dynamic set", 10_000) {
                        host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")?.optInt("changes") == 1
                    }
                    tapTag(host, "brush-pen-size")
                    host.awaitMain("Pen dynamics popover opens", 10_000) { findTag("brush-dynamics-popover") != null }
                    awaitNativeCaptureFrame(activity)
                    screenshot("validation/brush-settings/tablet-dynamics-light.png")
                    pressKey(android.view.KeyEvent.KEYCODE_ESCAPE)
                    host.awaitMain("Pen dynamics popover closes", 10_000) { findTag("brush-dynamics-popover") == null }
                    host.drain(obj("type" to "invoke", "command" to "reset_brush"))
                }

                val stampBeforePaintbrush = padStampDesc()
                host.drain(obj("type" to "select_brush", "id" to 4))
                host.awaitMain("$theme: Paintbrush selected and preview strip updated", 15_000) {
                    host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")?.optInt("preset") == 4 &&
                        padStampDesc() != null && padStampDesc() != stampBeforePaintbrush
                }
                val stampBeforePbSize = padStampDesc()
                host.drain(obj("type" to "set_tool_setting", "id" to "size", "value" to 200.0))
                host.awaitMain("$theme: Paintbrush 200 px redraws preview strip", 15_000) {
                    padStampDesc() != null && padStampDesc() != stampBeforePbSize
                }
                assertSameSlots(headerSlots(density), referenceSlots, "$theme: Paintbrush keeps header slots fixed")

                tapTag(host, "brush-section-pen")
                host.awaitMain("$theme: Pen section opens", 10_000) { findTag("brush-pen-remove-size@pressure") != null }
                val penCurveRect = screenRect(checkNotNull(findTag("effect-curve")))
                assertEquals("$theme: Pen curve plot width matches GTK 200 dp", 200.0, (penCurveRect.width / density).toDouble(), 3.0)
                assertEquals("$theme: Pen curve plot height matches GTK 200 dp", 200.0, (penCurveRect.height / density).toDouble(), 3.0)
                val penRowNode = checkNotNull(findTag("brush-pen-row-size@pressure"))
                val penValue = screenRect(checkNotNull(findTag("number-value-size@pressure")))
                val penRemove = screenRect(checkNotNull(findTag("brush-pen-remove-size@pressure")))
                val penRow0 = screenRect(penRowNode)
                val penRow1 = screenRect(checkNotNull(findTag("brush-pen-row-flow@pressure")))
                assertEquals("$theme: Pen amount row pitch matches GTK 56 dp", 56.0, ((penRow1.top - penRow0.top) / density).toDouble(), 3.0)
                assertTrue(
                    "$theme: Pen × aligns on value line (${penRemove.center.y} vs ${penValue.center.y})",
                    abs(penRemove.center.y - penValue.center.y) <= 2f * density && penRemove.left >= penValue.right - 2f * density,
                )
                awaitNativeCaptureFrame(activity)
                screenshot("validation/brush-settings/tablet-pen-$theme.png")

                tapTag(host, "brush-section-texture")
                host.awaitMain("$theme: Texture well renders", 10_000) { findTag("brush-well-texture") != null }
                val tex0 = screenRect(checkNotNull(findTag("brush-texture-tile-0")))
                val tex4 = screenRect(checkNotNull(findTag("brush-texture-tile-4")))
                val tex5 = screenRect(checkNotNull(findTag("brush-texture-tile-5")))
                assertTrue("$theme: Texture well uses 5 columns", abs(tex4.top - tex0.top) <= 2f * density && tex5.top > tex0.bottom)
                assertEquals("$theme: Texture well row pitch matches GTK 56 dp", 56.0, ((tex5.top - tex0.top) / density).toDouble(), 2.0)
                awaitNativeCaptureFrame(activity)
                screenshot("validation/brush-settings/tablet-texture-$theme.png")
                host.drain(obj("type" to "set_tool_setting", "id" to "size", "value" to 92.0))

                if (theme == "light") {
                    host.drain(obj("type" to "select_brush", "id" to 8))
                    if (host.snapshot!!.getJSONObject("state").optBoolean("brush_changed")) {
                        host.drain(obj("type" to "invoke", "command" to "reset_brush"))
                    }
                    tapTag(host, "brush-section-tip")
                    host.awaitMain("Spray Tip ready for duplicate", 10_000) {
                        host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")?.optInt("preset") == 8 &&
                            findTag("brush-row-tip_shape") != null
                    }
                    host.drain(obj("type" to "brush_settings", "action" to obj("type" to "duplicate")))
                    host.awaitMain("Duplicate creates own brush and starts naming", 10_000) {
                        val bs = host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")
                        (bs?.optInt("preset") ?: 0) >= (1 shl 24) && bs?.optBoolean("naming") == true
                    }
                    val ownId = host.snapshot!!.getJSONObject("state").getJSONObject("brush").getInt("preset")
                    host.drain(obj("type" to "brush_settings", "action" to obj("type" to "rename", "id" to ownId, "name" to "Mist")))
                    host.awaitMain(
                        "Own brush renamed and swatch rendered",
                        15_000,
                        {
                            val bs = host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")
                            "title=${bs?.optString("title")} naming=${bs?.optBoolean("naming")} ownId=$ownId preview=${findTag("brush-preview-$ownId") != null} subtool=${findTag("subtool-Mist") != null}"
                        },
                    ) {
                        host.snapshot!!.getJSONObject("state").objectOrNull("brush_settings")?.optString("title") == "Mist" &&
                            findTag("brush-preview-$ownId") != null
                    }
                    awaitNativeCaptureFrame(activity)
                    screenshot("validation/brush-settings/tablet-own-copy-light.png")
                    host.drain(obj("type" to "brush_settings", "action" to obj("type" to "delete")))
                }

                host.drain(obj("type" to "invoke", "command" to "hand"))
                host.awaitMain("$theme: Hand shrinks panel", 10_000) { findTag("brush-settings-collapsed") != null }
                host.drain(obj("type" to "select_brush", "id" to 8))
                host.awaitMain("$theme: Selecting brush restores panel", 10_000) { findTag("brush-settings-pad") != null }

                tapTag(host, "brush-settings-close")
                host.awaitMain("$theme: Close button closes panel", 10_000) { findTag("brush-settings-panel") == null }
            }
        }
    }

    @Test
    fun phoneBrushSettingsJourney() {
        wakeDevice()
        launchCapy().use { scenario ->
            capy.portrait(scenario)
            val activity = scenario.activity()
            val host = activity.host
            val density = activity.resources.displayMetrics.density
            awaitCanvasReady(host)
            assertNotNull("phone journey requires phone layout", host.snapshot!!.getJSONObject("layout").objectOrNull("phone"))

            for (theme in listOf("light", "dark")) {
                host.drain(obj("type" to "system_theme_changed", "theme" to theme, "accent" to JSONObject.NULL))
                host.drain(obj("type" to "set_theme", "theme" to theme))
                assertEquals(
                    "$theme: default accent matches GTK",
                    "#3584e4",
                    host.snapshot!!.getJSONObject("state").getJSONObject("palette").getString("accent"),
                )
                host.drain(obj("type" to "invoke", "command" to "brush"))
                host.drain(obj("type" to "select_brush", "id" to 8))
                if (host.snapshot!!.getJSONObject("state").optBoolean("brush_changed")) {
                    host.drain(obj("type" to "invoke", "command" to "reset_brush"))
                }
                host.drain(obj("type" to "invoke", "command" to "fit_canvas"))
                host.drain(obj("type" to "brush_settings", "action" to obj("type" to "open")))
                host.awaitMain("$theme phone bottom sheet opens and strip renders", 20_000) {
                    findTag("brush-settings-panel") != null && findTag("brush-settings-pad-image") != null
                }

                val view = host.snapshot!!.getJSONObject("state").getJSONObject("brush_settings")
                assertTrue("$theme: phone mode active", view.getBoolean("phone") && view.getBoolean("narrow"))
                val panelRect = screenRect(checkNotNull(findTag("brush-settings-panel")))
                val padRect = screenRect(checkNotNull(findTag("brush-settings-pad")))
                val screenH = activity.window.decorView.height.toFloat()
                assertTrue("$theme: phone sheet leaves exposed canvas above ($panelRect in $screenH)", panelRect.top > screenH * 0.38f)
                assertEquals("$theme: phone preview strip is 64 dp", 64.0, (padRect.height / density).toDouble(), 2.0)

                val revBefore = host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision")
                dragWindow(
                    activity,
                    Offset(padRect.left + padRect.width * 0.2f, padRect.center.y),
                    Offset(padRect.left + padRect.width * 0.8f, padRect.center.y),
                )
                SystemClock.sleep(150)
                assertEquals("$theme: stroke on phone sheet never paints canvas", revBefore, host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision"))

                val rootLoc = IntArray(2)
                instrumentation.runOnMainSync { checkNotNull(findTag("workspace")).first.view.getLocationOnScreen(rootLoc) }
                val workArea = host.snapshot!!.getJSONObject("layout").getJSONObject("phone").getJSONObject("work_area")
                val workTop = rootLoc[1] + workArea.number("y") * density
                val aboveY = (workTop + panelRect.top) * 0.5f
                dragWindow(
                    activity,
                    Offset(panelRect.center.x - 50f * density, aboveY),
                    Offset(panelRect.center.x + 50f * density, aboveY + 20f * density),
                )
                host.awaitMain(
                    "$theme: painting canvas above phone sheet commits stroke",
                    15_000,
                    {
                        val st = host.snapshot!!.getJSONObject("state")
                        val undo = st.array("commands").objects().firstOrNull { it.getString("id") == "undo" }?.optBoolean("enabled")
                        "rev=${st.getJSONObject("document_file").getLong("revision")} before=$revBefore undo=$undo panel=$panelRect aboveY=$aboveY workTop=$workTop bsBounds=${host.brushSettingsBounds} cam=${st.optJSONObject("camera")} tool=${st.getJSONObject("layer_tools").getString("tool")}"
                    },
                ) {
                    host.snapshot!!.getJSONObject("state").getJSONObject("document_file").getLong("revision") > revBefore
                }

                awaitNativeCaptureFrame(activity)
                screenshot("validation/brush-settings/phone-tip-$theme.png")

                tapTag(host, "brush-settings-close")
                host.awaitMain("$theme: Close button closes phone sheet", 10_000) { findTag("brush-settings-panel") == null }
            }
        }
    }
}

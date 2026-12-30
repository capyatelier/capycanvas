package art.capycanvas.gpu.test

import android.content.Intent
import android.graphics.Rect
import android.net.Uri
import android.os.SystemClock
import android.provider.DocumentsContract
import android.view.KeyEvent
import android.view.accessibility.AccessibilityNodeInfo
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File

class DocumentsTest : InstalledApp() {
    private val drawing get() = File(TestDocuments.folder, "Harbour.capy")

    @Before fun aDrawingInTheTestFolder() {
        TestDocuments.answer = TestDocuments.Answer.READY
        TestDocuments.listedSoFar = emptySet()
        TestDocuments.refusesWriting = false
        TestDocuments.folder.deleteRecursively()
        TestDocuments.folder.mkdirs()
        drawing.writeBytes(bytes("app-preview.capy"))
        english()
    }

    @Test fun anOfflineDocumentIsNotGoneAndAnEmptiedOneIsRepaired() {
        open(DocumentsContract.buildDocumentUri(TestDocuments.AUTHORITY, "documents/Harbour.capy"), 0)
        shown("Drawing canvas")
        paint()
        saveAndExpect("the first save") { !it.contentEquals(bytes("app-preview.capy")) }

        val saved = drawing.readBytes()
        TestDocuments.answer = TestDocuments.Answer.OFFLINE
        paint()
        save()
        assertStillInTheApp("offline")
        assertArrayEquals(saved, drawing.readBytes())

        TestDocuments.answer = TestDocuments.Answer.READY
        TestDocuments.refusesWriting = true
        save()
        assertStillInTheApp("a refused write")
        assertEquals("the refused write emptied the file", 0, drawing.length())

        TestDocuments.refusesWriting = false
        saveAndExpect("the repair") { it.size > saved.size / 2 }
        assertStillInTheApp("the repair")
    }

    @Test fun anAddedFolderThatGivesNoFullListKeepsItsDrawing() {
        openAddedFolder()
        tap("Harbour")
        shown("Drawing canvas")
        for (answer in listOf(TestDocuments.Answer.LOADING, TestDocuments.Answer.NO_LIST, TestDocuments.Answer.OFFLINE)) {
            val saved = drawing.readBytes()
            TestDocuments.answer = answer
            paint()
            save()
            assertStillInTheApp("$answer")
            assertArrayEquals("$answer", saved, drawing.readBytes())
            assertEquals("$answer", listOf("Harbour.capy"), documents())
            TestDocuments.answer = TestDocuments.Answer.READY
            saveAndExpect("the save after $answer") { !it.contentEquals(saved) }
            assertEquals("after $answer", listOf("Harbour.capy"), documents())
        }
    }

    @Test fun aListedDrawingIsSavedWhileTheRestOfItsFolderLoads() {
        openAddedFolder()
        tap("Harbour")
        shown("Drawing canvas")
        val saved = drawing.readBytes()
        TestDocuments.listedSoFar = setOf("Harbour.capy")
        TestDocuments.answer = TestDocuments.Answer.LOADING
        paint()
        saveAndExpect("the save while the folder loads") { !it.contentEquals(saved) }
        assertEquals(listOf("Harbour.capy"), documents())
    }

    @Test fun aFolderWithARemarkTakesDrawingsButIsNeverDeleted() {
        val studies = File(TestDocuments.folder, "Studies").apply { mkdirs() }
        for (file in listOf(File(studies, "Meadow.capy"), File(TestDocuments.folder, "Page.capy"))) drawing.copyTo(file)
        TestDocuments.answer = TestDocuments.Answer.REMARK
        openAddedFolder()
        deleteCard("Studies")
        SystemClock.sleep(3_000)
        assertEquals(listOf("Meadow.capy"), studies.list()!!.toList())

        val saved = drawing.readBytes()
        tap("Harbour")
        shown("Drawing canvas")
        paint()
        saveAndExpect("the save over a drawing") { !it.contentEquals(saved) }
        tap("Gallery")
        saveNewDrawing()
        awaitDocuments("a new drawing") { it.size == 4 }

        tap("Gallery")
        deleteCard("Page")
        awaitDocuments("one drawing deleted") { "Page.capy" !in it && it.size == 3 }
        assertEquals(listOf("Page.capy"), File(TestDocuments.folder, ".recently-deleted").list()!!.filter { it.endsWith(".capy") })
        assertEquals(listOf("Meadow.capy"), studies.list()!!.toList())
    }

    @Test fun aNewDrawingStaysOpenUntilItsFolderIsListedCompletely() {
        TestDocuments.listedSoFar = setOf("Harbour.capy")
        TestDocuments.answer = TestDocuments.Answer.LOADING
        openAddedFolder()
        saveNewDrawing()
        assertTrue("unsaved: ${texts()}", texts().any { it.startsWith("• Untitled") })
        assertEquals(listOf("Harbour.capy"), documents())
        TestDocuments.answer = TestDocuments.Answer.READY
        save()
        awaitDocuments("the save once the folder is listed") { it.size == 2 }
    }

    @Test fun aFolderDeletedWhileItLoadsKeepsTheDrawingsThatWereNotListedYet() {
        val studies = File(TestDocuments.folder, "Studies").apply { mkdirs() }
        val (listed, unlisted) = File(studies, "Meadow.capy") to File(studies, "Sea.capy")
        for (file in listOf(listed, unlisted)) drawing.copyTo(file)
        TestDocuments.answer = TestDocuments.Answer.LOADING
        TestDocuments.listedSoFar = setOf("Harbour.capy", "Studies", "Meadow.capy")
        openAddedFolder()
        deleteCard("Studies")
        SystemClock.sleep(3_000)
        assertTrue("an unlisted drawing is gone", unlisted.exists())
        assertTrue("a drawing moved before the folder was listed", listed.exists())

        tap("Studies")
        awaitText("the listed drawing shows") { texts -> texts.any { it.startsWith("Meadow") } && texts.none { it.startsWith("Sea") } }
        assertTrue("nothing waits for the rest", TestDocuments.watchedLists.isNotEmpty())
        assertNoListIsAskedFor("while it loads")
        TestDocuments.finishLoading(instrumentation.context, "documents/Studies")
        awaitText("the rest shows by itself") { texts -> texts.any { it.startsWith("Sea") } }
        assertEquals("the folder is still watched", emptySet<Any>(), TestDocuments.watchedLists.toSet())
        assertNoListIsAskedFor("after it loaded")

        shell("input keyevent KEYCODE_BACK")
        deleteCard("Studies")
        val until = SystemClock.uptimeMillis() + 20_000
        while (studies.exists() && SystemClock.uptimeMillis() < until) SystemClock.sleep(250)
        assertEquals("deleted: ${texts()}", listOf(false, listOf("Meadow.capy", "Sea.capy")),
            listOf(studies.exists(), File(TestDocuments.folder, ".recently-deleted").list()!!.filter { it.endsWith(".capy") }.sorted()))
    }

    private fun assertNoListIsAskedFor(moment: String) {
        SystemClock.sleep(1_000)
        val before = TestDocuments.listsAskedFor.get()
        SystemClock.sleep(6_000)
        assertEquals("the app keeps asking $moment", before, TestDocuments.listsAskedFor.get())
    }

    private fun openAddedFolder() {
        val tree = DocumentsContract.buildTreeDocumentUri(TestDocuments.AUTHORITY, "documents")
        open(tree, Intent.FLAG_GRANT_PREFIX_URI_PERMISSION)
        awaitText("the app takes the folder") { it.isNotEmpty() }
        SystemClock.sleep(3_000)
        shell("am force-stop $target")
        put("files/settings.json", JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "en"))
            .put("gallery_added_folders", JSONArray().put(JSONObject().put("id", "added-1").put("label", "Sketchbook").put("token", tree.toString())))
            .toString().toByteArray())
        shell("am start -W -n $target/art.capycanvas.gpu.GpuActivity")
        val until = SystemClock.uptimeMillis() + 60_000
        do tap("Sketchbook") while (texts().none { it.startsWith("Harbour") } && SystemClock.uptimeMillis() < until)
    }

    private fun saveNewDrawing() {
        tap("New drawing")
        tap("Create")
        shown("Drawing canvas")
        paint()
        save()
    }

    private fun awaitDocuments(what: String, ready: (List<String>) -> Boolean) {
        val until = SystemClock.uptimeMillis() + 20_000
        while (!ready(documents()) && SystemClock.uptimeMillis() < until) SystemClock.sleep(250)
        assertTrue("$what: ${documents()} ${texts()}", ready(documents()))
    }

    private fun deleteCard(label: String) {
        val card = shown(label).last()
        assertTrue("$label takes the focus", card.performAction(AccessibilityNodeInfo.ACTION_FOCUS))
        SystemClock.sleep(1_000)
        shell("input keyevent KEYCODE_FORWARD_DEL")
    }

    private fun documents() = TestDocuments.folder.list()!!.filter { it != ".recently-deleted" }.sorted()

    private fun open(uri: Uri, grant: Int) = instrumentation.context.startActivity(Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, "application/octet-stream").setClassName(target, "art.capycanvas.gpu.GpuActivity")
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or grant))

    private fun shown(label: String): List<AccessibilityNodeInfo> {
        awaitText("$label is on screen") { texts -> texts.any { it.startsWith(label) } }
        SystemClock.sleep(1_000)
        return nodes().filter { node -> texts(node).any { it.startsWith(label) } }
    }

    private fun tap(label: String) =
        Rect().also(shown(label).first()::getBoundsInScreen).let { shell("input tap ${it.centerX()} ${it.centerY()}") }

    private fun paint() {
        val size = instrumentation.context.resources.displayMetrics.run { widthPixels to heightPixels }
        val (x, y) = size.first / 2 to size.second / 2
        shell("input stylus swipe $x $y ${x + 60} ${y + 60} 300")
        SystemClock.sleep(1_000)
    }

    private fun save() {
        val now = SystemClock.uptimeMillis()
        for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP))
            instrumentation.uiAutomation.injectInputEvent(KeyEvent(now, now, action, KeyEvent.KEYCODE_S, 0, KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON), true)
        SystemClock.sleep(3_000)
    }

    private fun saveAndExpect(what: String, ready: (ByteArray) -> Boolean) {
        save()
        val until = SystemClock.uptimeMillis() + 20_000
        while (!ready(drawing.readBytes()) && SystemClock.uptimeMillis() < until) SystemClock.sleep(250)
        assertTrue("$what: ${texts()}", ready(drawing.readBytes()))
    }

    private fun assertStillInTheApp(step: String) =
        assertEquals("$step opened another app", target, instrumentation.uiAutomation.rootInActiveWindow?.packageName?.toString())
}

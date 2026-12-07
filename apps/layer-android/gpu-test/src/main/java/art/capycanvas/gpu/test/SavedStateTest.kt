package art.capycanvas.gpu.test

import android.database.sqlite.SQLiteDatabase
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import java.io.File
import java.util.UUID

class SavedStateTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val target = InstrumentationRegistry.getArguments().getString("capyPackage") ?: "art.capycanvas.gpu"
    private val scratch get() = File(instrumentation.context.cacheDir, "saved-state").apply { mkdirs() }

    @Before fun freshInstall() {
        require(target !in listOf("art.capycanvas", "art.capycanvas.editor")) { "Saved-state tests clear the data of $target" }
        shell("am force-stop $target")
        shell("pm clear $target")
        scratch.deleteRecursively()
        shell("input keyevent KEYCODE_WAKEUP")
        shell("wm dismiss-keyguard")
    }

    @After fun stop() {
        shell("am force-stop $target")
    }

    @Test fun damagedWorkspaceStoreIsKeptAndTheShippedSettingsAreRead() {
        val bytes = "damaged SQLite store".toByteArray()
        sharedPreferences(JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "de")).toString())
        put("files/workspaces/workspaces.sqlite3", bytes)
        launch()
        awaitText("the damaged notice in the language saved by the shipped app") { DAMAGED_DE in it }
        settle()
        val damaged = copies().filter { it.startsWith("workspaces.damaged.") }
        assertEquals(1, damaged.size)
        assertArrayEquals(bytes, pull("files/workspaces/${damaged.single()}"))
        launch()
        assertQuiet("relaunch")
        settle()
        assertArrayEquals(bytes, pull("files/workspaces/${copies().single { it.startsWith("workspaces.damaged.") }}"))
        assertTrue("workspaces.sqlite3" in list("files/workspaces"))
    }

    @Test fun savedSettingsFileWinsOverTheShippedSettings() {
        sharedPreferences(JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "de")).toString())
        put("files/settings.json", JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "en")).toString().toByteArray())
        put("files/workspaces/workspaces.sqlite3", "damaged SQLite store".toByteArray())
        launch()
        val shown = awaitText("the damaged notice in the language of settings.json") { DAMAGED_EN in it }
        assertFalse(DAMAGED_DE in shown)
    }

    @Test fun damagedWorkspaceStoreInstallsItsNewestCopy() {
        english()
        val database = releasedStore(retained = true)
        val editing = editing(database)
        put("files/workspaces/workspaces.sqlite3", "damaged SQLite store".toByteArray())
        val before = copies()
        launch()
        awaitText("the damaged store is replaced by its earlier copy") { RESTORED_EN in it }
        settle()
        val after = copies()
        assertEquals(1, after.count { it.startsWith("workspaces.damaged.") })
        assertTrue("the installed copy is consumed: $before $after", before.none { it in after })
        assertEquals(editing, editing(pullStore()))
        launch()
        assertQuiet("relaunch")
        settle()
        assertEquals(after, copies())
    }

    @Test fun unreadableEditingEntriesStayQuietAcrossLaunches() {
        english()
        val database = File(scratch, "editing/workspaces.sqlite3").also { asset("workspaces.sqlite3", it) }
        val stored = open(database).use { db ->
            val editing = db.rawQuery("SELECT json FROM editing WHERE id=1", null).use { it.moveToFirst(); JSONObject(it.getString(0)) }
            assertTrue("released palettes exist", editing.getJSONObject("color_library").getJSONArray("palettes").length() > 0)
            editing.getJSONObject("color_library").getJSONArray("palettes").put(JSONObject().put("id", "bad"))
            editing.getJSONObject("tool_slots").getJSONObject("choices").put("unknown-slot", "unknown-choice")
            db.execSQL("UPDATE editing SET json=? WHERE id=1", arrayOf(editing.toString()))
            editing.toString()
        }
        releasedStore(retained = false, database = database)
        for (launch in 1..3) {
            launch()
            assertQuiet("launch $launch")
            settle()
            assertEquals("launch $launch rewrote no editing entry", stored, editing(pullStore()))
        }
    }

    @Test fun releasedWorkspacesOpenWithoutAsking() {
        english()
        val ids = listOf("builtin:workspace:painter", "builtin:workspace:illustrator", "builtin:workspace:photographer")
        val released = JSONObject(text("web-store-1.0.12.json")).getJSONObject("items")
        val database = File(scratch, "released/workspaces.sqlite3").also { asset("workspaces.sqlite3", it) }
        open(database).use { db ->
            for (id in ids) db.execSQL("UPDATE items SET content=? WHERE id=?",
                arrayOf(released.getJSONObject(id).getJSONObject("entity").getJSONObject("content").toString(), id))
        }
        releasedStore(retained = false, database = database)
        val before = items(database, ids)
        for (launch in 1..2) {
            launch()
            assertQuiet("launch $launch")
            settle()
            assertEquals("launch $launch rewrote no released workspace", before, items(pullStore(), ids))
        }
    }

    @Test fun releasedStoreKeepsEditingPreferencesAndPresetsAfterRestart() {
        sharedPreferences(text("settings.json"))
        val presets = bytes("export-presets")
        put("files/workspaces/workspaces.sqlite3", bytes("workspaces.sqlite3"))
        put("files/export-presets", presets)
        for (launch in 1..2) {
            launch()
            assertQuiet("launch $launch")
            settle()
            assertEquals(versionName(), JSONObject(String(pull("files/workspaces/last-version"))).getString("version"))
            assertEquals(1, copies().count { it.startsWith("workspaces.earlier.") })
            assertArrayEquals(presets, pull("files/export-presets"))
            assertFalse("reading the shipped settings writes none", "settings.json" in list("files"))
        }
    }

    private fun english() = sharedPreferences(JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "en")).toString())

    private fun releasedStore(retained: Boolean, database: File = File(scratch, "store/workspaces.sqlite3").also { asset("workspaces.sqlite3", it) }): File {
        val version = versionName()
        put("files/workspaces/workspaces.sqlite3", database.readBytes())
        val copies = JSONArray()
        if (retained) {
            val name = "workspaces.$version.${UUID.randomUUID()}.sqlite3"
            put("files/workspaces/$name", database.readBytes())
            copies.put(JSONObject().put("id", name).put("bytes", database.length()))
        }
        put("files/workspaces/last-version", JSONObject().put("version", version).put("unreadable_identity", JSONObject.NULL).put("copies", copies).toString().toByteArray())
        return database
    }

    private fun sharedPreferences(settings: String) {
        val escaped = settings.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\"", "&quot;")
        put("shared_prefs/capy-canvas.xml", ("<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n" +
            "<map>\n    <string name=\"settings\">$escaped</string>\n</map>\n").toByteArray())
    }

    private fun launch() {
        shell("am force-stop $target")
        shell("am start -W -n $target/art.capycanvas.gpu.GpuActivity")
        awaitText("the app's interface") { it.isNotEmpty() }
    }

    private fun settle() {
        SystemClock.sleep(3_000)
        shell("am force-stop $target")
    }

    private fun assertQuiet(step: String) {
        val until = SystemClock.uptimeMillis() + 5_000
        while (SystemClock.uptimeMillis() < until) {
            val shown = texts()
            shown.firstOrNull { text -> LOUD.any { text.startsWith(it) } }?.let { fail("$step: $it") }
            SystemClock.sleep(250)
        }
    }

    private fun awaitText(what: String, ready: (List<String>) -> Boolean): List<String> {
        val until = SystemClock.uptimeMillis() + 120_000
        var shown = emptyList<String>()
        while (SystemClock.uptimeMillis() < until) {
            shown = texts()
            if (ready(shown)) return shown
            SystemClock.sleep(250)
        }
        fail("$what: $shown")
        return shown
    }

    private fun texts(): List<String> {
        val root = instrumentation.uiAutomation.rootInActiveWindow ?: return emptyList()
        if (root.packageName?.toString() != target) return emptyList()
        val found = mutableListOf<String>()
        fun visit(node: AccessibilityNodeInfo) {
            listOfNotNull(node.text, node.contentDescription).mapTo(found) { it.toString().filterNot { c -> c == '⁨' || c == '⁩' } }
            for (index in 0 until node.childCount) node.getChild(index)?.let(::visit)
        }
        visit(root)
        return found
    }

    private fun copies() = list("files/workspaces").filter { it.startsWith("workspaces.") && it.endsWith(".sqlite3") && it != "workspaces.sqlite3" }.toSet()

    private fun list(directory: String) = String(run("run-as $target ls -1 $directory")).lines().filter(String::isNotBlank)

    private fun pull(path: String) = run("run-as $target cat $path")

    private fun pullStore(): File {
        val directory = File(scratch, "pulled-${UUID.randomUUID()}").apply { mkdirs() }
        val names = list("files/workspaces")
        for (name in listOf("workspaces.sqlite3", "workspaces.sqlite3-wal").filter { it in names })
            File(directory, name).writeBytes(pull("files/workspaces/$name"))
        return File(directory, "workspaces.sqlite3")
    }

    private fun put(path: String, bytes: ByteArray) {
        path.substringBeforeLast('/', "").takeIf(String::isNotEmpty)?.let { run("run-as $target mkdir -p $it") }
        run("run-as $target tee $path", bytes)
    }

    private fun versionName() = Regex("versionName=(\\S+)").find(String(run("dumpsys package $target")))!!.groupValues[1]

    private fun editing(database: File) = open(database).use { db ->
        db.rawQuery("SELECT json FROM editing WHERE id=1", null).use { it.moveToFirst(); it.getString(0) }
    }

    private fun items(database: File, ids: List<String>) = open(database).use { db ->
        ids.map { id -> db.rawQuery("SELECT content FROM items WHERE id=?", arrayOf(id)).use { it.moveToFirst(); it.getString(0) } }
    }

    private fun open(database: File) = SQLiteDatabase.openDatabase(database.path, null, SQLiteDatabase.OPEN_READWRITE or SQLiteDatabase.NO_LOCALIZED_COLLATORS)

    private fun asset(name: String, destination: File) {
        destination.parentFile!!.mkdirs()
        destination.writeBytes(bytes(name))
    }

    private fun bytes(name: String) = instrumentation.context.assets.open(name).use { it.readBytes() }

    private fun text(name: String) = String(bytes(name))

    private fun shell(command: String) = String(run(command))

    private fun run(command: String, input: ByteArray? = null): ByteArray {
        val (output, stdin) = instrumentation.uiAutomation.executeShellCommandRw(command).let { it[0] to it[1] }
        val writer = Thread { ParcelFileDescriptor.AutoCloseOutputStream(stdin).use { stream -> input?.let(stream::write) } }.apply { start() }
        return ParcelFileDescriptor.AutoCloseInputStream(output).use { it.readBytes() }.also { writer.join() }
    }

    private companion object {
        const val DAMAGED_EN = "Your saved workspaces were damaged. Capy Canvas started new ones."
        const val DAMAGED_DE = "Deine gespeicherten Arbeitsbereiche waren beschädigt. Capy Canvas hat neue angelegt."
        const val RESTORED_EN = "Your saved workspaces were damaged. Capy Canvas restored an earlier copy."
        val LOUD = listOf(
            "Your saved workspaces were damaged.",
            "Deine gespeicherten Arbeitsbereiche waren beschädigt.",
            "Your workspaces were saved by a newer version",
            "Capy Canvas can't open your saved workspaces.",
            "Workspace storage couldn't be opened.",
            "A newer version of Capy Canvas updated workspace storage.",
        )
    }
}

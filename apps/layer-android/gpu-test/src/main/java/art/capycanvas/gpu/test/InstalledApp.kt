package art.capycanvas.gpu.test

import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.fail
import org.junit.Before
import java.io.File

abstract class InstalledApp {
    protected val instrumentation = InstrumentationRegistry.getInstrumentation()
    protected val target = InstrumentationRegistry.getArguments().getString("capyPackage") ?: "art.capycanvas.gpu"
    protected val scratch get() = File(instrumentation.context.cacheDir, "saved-state").apply { mkdirs() }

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

    protected fun english() = sharedPreferences(JSONObject().put("version", 1).put("language", JSONObject().put("Explicit", "en")).toString())

    protected fun sharedPreferences(settings: String) {
        val escaped = settings.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\"", "&quot;")
        put("shared_prefs/capy-canvas.xml", ("<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n" +
            "<map>\n    <string name=\"settings\">$escaped</string>\n</map>\n").toByteArray())
    }

    protected fun awaitText(what: String, ready: (List<String>) -> Boolean): List<String> {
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

    protected fun texts(): List<String> = nodes().flatMap(::texts)

    protected fun texts(node: AccessibilityNodeInfo): List<String> =
        listOfNotNull(node.text, node.contentDescription).map { it.toString().filterNot { c -> c == '⁨' || c == '⁩' } }

    protected fun nodes(): List<AccessibilityNodeInfo> {
        val root = instrumentation.uiAutomation.rootInActiveWindow ?: return emptyList()
        if (root.packageName?.toString() != target) return emptyList()
        val found = mutableListOf<AccessibilityNodeInfo>()
        fun visit(node: AccessibilityNodeInfo) {
            found += node
            for (index in 0 until node.childCount) node.getChild(index)?.let(::visit)
        }
        visit(root)
        return found
    }

    protected fun list(directory: String) = String(run("run-as $target ls -1 $directory")).lines().filter(String::isNotBlank)

    protected fun pull(path: String) = run("run-as $target cat $path")

    protected fun put(path: String, bytes: ByteArray) {
        path.substringBeforeLast('/', "").takeIf(String::isNotEmpty)?.let { run("run-as $target mkdir -p $it") }
        run("run-as $target tee $path", bytes)
    }

    protected fun bytes(name: String) = instrumentation.context.assets.open(name).use { it.readBytes() }

    protected fun shell(command: String) = String(run(command))

    protected fun run(command: String, input: ByteArray? = null): ByteArray {
        val (output, stdin) = instrumentation.uiAutomation.executeShellCommandRw(command).let { it[0] to it[1] }
        val writer = Thread { ParcelFileDescriptor.AutoCloseOutputStream(stdin).use { stream -> input?.let(stream::write) } }.apply { start() }
        return ParcelFileDescriptor.AutoCloseInputStream(output).use { it.readBytes() }.also { writer.join() }
    }
}

package art.capycanvas.gpu

import android.app.Activity
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
import android.content.res.AssetManager
import android.content.res.Configuration
import android.os.Bundle
import art.capycanvas.ctk.CtkShell
import java.io.File

class GpuActivity : Activity() {
    private var presence = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary("layer_android_gpu")
        SystemMemory.attach(this)
        SystemStatus.attach(this)
        val debuggable = (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
        val storageOverride = if (debuggable) validatedSandboxPath(intent?.getStringExtra("capy_storage_dir")) else null
        val galleryFolder = if (debuggable) intent?.getStringExtra("capy_gallery_folder") else null
        if (debuggable && intent?.getBooleanExtra("capy_capture_language_key", false) == true) {
            android.system.Os.setenv("CAPY_CAPTURE_LANGUAGE_KEY", "1", true)
        }
        if (BuildConfig.CAPY_BENCH) intent?.getStringExtra("capy_bench_plan")?.let { benchPlan(it, File(filesDir, "bench").path) }
        presence = CtkShell.attach(this) {
            launch(
                filesDir.path,
                noBackupFilesDir.path,
                cacheDir.path,
                getSharedPreferences("capy-canvas", MODE_PRIVATE),
                assets,
                packageName,
                storageOverride,
                galleryFolder
            )
        }
        if (savedInstanceState == null) CtkShell.openIntent(this, intent)
    }

    override fun onStart() {
        super.onStart()
        CtkShell.started(presence)
    }

    override fun onResume() {
        super.onResume()
        CtkShell.resumed(presence)
    }

    override fun onPause() {
        CtkShell.paused(presence)
        super.onPause()
    }

    override fun onStop() {
        CtkShell.stopped(presence)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        CtkShell.openIntent(this, intent)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!CtkShell.activityResult(this, requestCode, resultCode, data)) super.onActivityResult(requestCode, resultCode, data)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        CtkShell.focusChanged(this, presence, hasFocus)
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() = CtkShell.back()

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        CtkShell.configurationChanged(newConfig)
    }

    private fun validatedSandboxPath(raw: String?): String? {
        if (raw.isNullOrBlank()) return null
        val candidate = runCatching { File(raw).canonicalFile }.getOrNull() ?: return null
        val allowed = listOf(filesDir, noBackupFilesDir, cacheDir).mapNotNull { runCatching { it.canonicalFile }.getOrNull() }
        return candidate.path.takeIf { path ->
            allowed.any { root -> path == root.path || path.startsWith(root.path + File.separator) }
        }
    }

    private companion object {
        @JvmStatic external fun benchPlan(relative: String, root: String)

        @JvmStatic external fun launch(
            files: String,
            noBackup: String,
            cache: String,
            preferences: SharedPreferences,
            assets: AssetManager,
            packageName: String,
            storageOverride: String?,
            galleryFolder: String?
        )
    }
}

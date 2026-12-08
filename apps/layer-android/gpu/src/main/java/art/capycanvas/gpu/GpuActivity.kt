package art.capycanvas.gpu

import android.app.Activity
import android.content.Intent
import android.content.SharedPreferences
import android.content.res.Configuration
import android.os.Bundle
import art.capycanvas.ctk.CtkShell

class GpuActivity : Activity() {
    private var presence = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary("layer_android_gpu")
        presence = CtkShell.attach(this) { launch(filesDir.path, noBackupFilesDir.path, cacheDir.path, getSharedPreferences("capy-canvas", MODE_PRIVATE)) }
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
        CtkShell.focusChanged(this, hasFocus)
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() = CtkShell.back()

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        CtkShell.configurationChanged()
    }

    private companion object {
        @JvmStatic external fun launch(files: String, noBackup: String, cache: String, preferences: SharedPreferences)
    }
}

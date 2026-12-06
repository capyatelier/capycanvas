package art.capycanvas.gpu

import android.app.Activity
import android.content.Intent
import android.content.res.Configuration
import android.os.Bundle
import art.capycanvas.ctk.CtkShell

class GpuActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary("layer_android_gpu")
        CtkShell.attach(this) { launch(filesDir.path, noBackupFilesDir.path, cacheDir.path) }
        if (savedInstanceState == null) CtkShell.openIntent(this, intent)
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

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        CtkShell.configurationChanged()
    }

    private companion object {
        @JvmStatic external fun launch(files: String, noBackup: String, cache: String)
    }
}

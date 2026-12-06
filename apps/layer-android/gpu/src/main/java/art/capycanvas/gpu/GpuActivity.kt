package art.capycanvas.gpu

import android.app.Activity
import android.os.Bundle
import art.capycanvas.ctk.CtkShell

class GpuActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        System.loadLibrary("layer_android_gpu")
        CtkShell.attach(this) { launch(filesDir.path, noBackupFilesDir.path, cacheDir.path) }
    }

    private companion object {
        @JvmStatic external fun launch(files: String, noBackup: String, cache: String)
    }
}

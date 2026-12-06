package art.capycanvas.ctk

import android.content.ContentProvider
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException
import java.util.UUID

class CtkClipboardProvider : ContentProvider() {
    companion object {
        private fun directory(context: Context) = File(context.cacheDir, "ctk-clipboard")

        fun publish(context: Context, png: ByteArray): Uri {
            val directory = directory(context).apply { mkdirs() }
            val name = "${UUID.randomUUID()}.png"
            File(directory, name).writeBytes(png)
            directory.listFiles()?.filter { it.name != name }?.forEach { it.delete() }
            return Uri.Builder().scheme(ContentResolver.SCHEME_CONTENT).authority("${context.packageName}.ctkclipboard").appendPath(name).build()
        }
    }

    private fun file(uri: Uri): File? {
        val directory = directory(context ?: return null)
        return uri.lastPathSegment?.let { File(directory, it) }?.takeIf { it.parentFile == directory && it.isFile }
    }

    override fun onCreate() = true

    override fun getType(uri: Uri) = "image/png"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
        ParcelFileDescriptor.open(file(uri) ?: throw FileNotFoundException(uri.toString()), ParcelFileDescriptor.MODE_READ_ONLY)

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, selectionArgs: Array<String>?, sortOrder: String?): Cursor? {
        val file = file(uri) ?: return null
        val columns = projection ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return MatrixCursor(columns).apply {
            addRow(columns.map { column -> when (column) { OpenableColumns.DISPLAY_NAME -> file.name; OpenableColumns.SIZE -> file.length(); else -> null } })
        }
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<String>?) = 0

    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<String>?) = 0
}

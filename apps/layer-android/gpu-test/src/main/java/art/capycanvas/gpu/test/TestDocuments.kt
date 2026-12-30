package art.capycanvas.gpu.test

import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.os.Bundle
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.DocumentsProvider
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicInteger

class TestDocuments : DocumentsProvider() {
    enum class Answer { READY, REMARK, OFFLINE, LOADING, NO_LIST }

    companion object {
        const val AUTHORITY = "art.capycanvas.gpu.test.documents"
        @Volatile var answer = Answer.READY
        @Volatile var listedSoFar = emptySet<String>()
        @Volatile var refusesWriting = false
        val watchedLists = CopyOnWriteArraySet<Cursor>()
        val listsAskedFor = AtomicInteger()
        lateinit var folder: File

        fun finishLoading(context: Context, documentId: String) {
            answer = Answer.READY
            context.contentResolver.notifyChange(DocumentsContract.buildChildDocumentsUri(AUTHORITY, documentId), null)
        }
    }

    override fun onCreate(): Boolean {
        folder = File(context!!.cacheDir, "documents")
        return true
    }

    override fun queryRoots(projection: Array<String>?): Cursor = MatrixCursor(arrayOf(DocumentsContract.Root.COLUMN_ROOT_ID))

    override fun queryDocument(documentId: String, projection: Array<String>?): Cursor {
        if (answer == Answer.OFFLINE) throw FileNotFoundException("The server can't be reached")
        return rows(listOf(file(documentId)))
    }

    override fun queryChildDocuments(parentDocumentId: String, projection: Array<String>?, sortOrder: String?): Cursor? {
        listsAskedFor.incrementAndGet()
        if (answer == Answer.OFFLINE) throw FileNotFoundException("The server can't be reached")
        if (answer == Answer.NO_LIST) return null
        val files = file(parentDocumentId).listFiles()!!.toList()
        if (answer == Answer.READY) return rows(files)
        if (answer == Answer.REMARK) return rows(files).apply {
            extras = Bundle().apply { putString(DocumentsContract.EXTRA_INFO, "This server is read slowly") }
        }
        return rows(files.filter { it.name in listedSoFar }).apply {
            extras = Bundle().apply { putBoolean(DocumentsContract.EXTRA_LOADING, true) }
            setNotificationUri(context!!.contentResolver, DocumentsContract.buildChildDocumentsUri(AUTHORITY, parentDocumentId))
            watchedLists += this
        }
    }

    override fun openDocument(documentId: String, mode: String, signal: CancellationSignal?): ParcelFileDescriptor {
        if (answer == Answer.OFFLINE) throw FileNotFoundException("The server can't be reached")
        val opened = ParcelFileDescriptor.open(file(documentId), ParcelFileDescriptor.parseMode(mode))
        if ('w' !in mode || !refusesWriting) return opened
        opened.close()
        return ParcelFileDescriptor.open(file(documentId), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun createDocument(parentDocumentId: String, mimeType: String, displayName: String): String =
        "$parentDocumentId/$displayName".also { id -> file(id).run { if (mimeType == Document.MIME_TYPE_DIR) mkdir() else createNewFile() } }

    override fun renameDocument(documentId: String, displayName: String): String =
        "${documentId.substringBeforeLast('/')}/$displayName".also { file(documentId).renameTo(file(it)) }

    override fun moveDocument(documentId: String, fromParentId: String, toParentId: String): String =
        "$toParentId/${documentId.substringAfterLast('/')}".also { file(documentId).renameTo(file(it)) }

    override fun deleteDocument(documentId: String) { file(documentId).deleteRecursively() }

    override fun isChildDocument(parentDocumentId: String, documentId: String) = documentId.startsWith("$parentDocumentId/")

    private fun file(documentId: String) = File(folder.parentFile, documentId)

    private class Rows : MatrixCursor(arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE,
        Document.COLUMN_SIZE, Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS)) {
        override fun close() {
            super.close()
            watchedLists -= this
        }
    }

    private fun rows(files: List<File>) = Rows().apply {
        for (file in files) addRow(arrayOf<Any>(file.relativeTo(folder.parentFile!!).path, file.name,
            if (file.isDirectory) Document.MIME_TYPE_DIR else "application/octet-stream", file.length(), file.lastModified(),
            Document.FLAG_SUPPORTS_WRITE or Document.FLAG_SUPPORTS_RENAME or Document.FLAG_SUPPORTS_DELETE or Document.FLAG_DIR_SUPPORTS_CREATE))
    }
}

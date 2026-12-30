package art.capycanvas.ctk

import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.database.ContentObserver
import android.database.Cursor
import android.net.Uri
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.MediaStore
import android.provider.OpenableColumns
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.atomic.AtomicLong

internal const val SAF_TEMP_PREFIX = ".tmp-"
internal const val SAF_BACKUP_PREFIX = ".tmp-bak-"
internal const val STALE_TEMP_AGE_MS = 24L * 60L * 60L * 1000L
internal const val GALLERY_TRASH_DIR = ".recently-deleted"
internal const val MAX_FOLDER_DEPTH = 8
internal const val MAX_LISTED_FOLDERS = 2000

internal fun likePrefix(path: String): String =
    path.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"

internal data class SafRecoveryEntry(
    val docId: String,
    val name: String,
    val isDir: Boolean,
    val modifiedMs: Long
)

internal sealed interface SafRecoveryAction {
    data class Restore(val docId: String, val targetName: String) : SafRecoveryAction
    data class Delete(val docId: String) : SafRecoveryAction
}

internal fun isManagedBackupTarget(target: String): Boolean =
    !target.startsWith(SAF_TEMP_PREFIX) && (
        target == ".meta.json"
            || (target.length > ".capy".length && target.endsWith(".capy", ignoreCase = true))
    )

internal fun isManagedTempName(name: String): Boolean {
    if (!name.startsWith(SAF_TEMP_PREFIX) || !name.endsWith(".capy")) return false
    val body = name.substring(SAF_TEMP_PREFIX.length, name.length - ".capy".length)
    val dash = body.indexOf('-')
    if (dash <= 0 || dash >= body.length - 1 || body.indexOf('-', dash + 1) >= 0) return false
    return body.substring(0, dash).all { it in '0'..'9' }
        && body.substring(dash + 1).all { it in '0'..'9' }
}

internal fun planSafDirRecovery(
    entries: List<SafRecoveryEntry>,
    nowMs: Long
): List<SafRecoveryAction> {
    val presentNames = entries.mapTo(HashSet()) { it.name }
    val actions = ArrayList<SafRecoveryAction>()
    for (entry in entries) {
        if (entry.isDir) continue
        if (entry.name.startsWith(SAF_BACKUP_PREFIX)) {
            val target = entry.name.removePrefix(SAF_BACKUP_PREFIX)
            if (!isManagedBackupTarget(target)) continue
            if (presentNames.contains(target)) {
                actions += SafRecoveryAction.Delete(entry.docId)
            } else {
                actions += SafRecoveryAction.Restore(entry.docId, target)
                presentNames.add(target)
            }
        } else if (
            isManagedTempName(entry.name)
            && entry.modifiedMs > 0L
            && nowMs > entry.modifiedMs
            && (nowMs - entry.modifiedMs) >= STALE_TEMP_AGE_MS
        ) {
            actions += SafRecoveryAction.Delete(entry.docId)
        }
    }
    return actions
}

object CtkGalleryStorage {
    private const val MIME_CAPY = "application/octet-stream"
    private const val MIME_DIR = DocumentsContract.Document.MIME_TYPE_DIR
    private const val EXTERNAL_AUTHORITY = "com.android.externalstorage.documents"

    private val tempSeq = AtomicLong(1L)
    private val safWriteLock = Any()
    @Volatile private var observer: ContentObserver? = null
    private val loadingWatches = HashMap<Uri, List<AutoCloseable>>()

    fun initialTreeUri(folderName: String): String =
        DocumentsContract.buildDocumentUri(
            EXTERNAL_AUTHORITY,
            defaultDocumentId(folderName)
        ).toString()

    fun isDefaultTree(uri: Uri, folderName: String): Boolean =
        uri.authority == EXTERNAL_AUTHORITY &&
            runCatching { DocumentsContract.getTreeDocumentId(uri) == defaultDocumentId(folderName) }.getOrDefault(false)

    fun externalStorageTree(uri: Uri): Boolean = uri.authority == EXTERNAL_AUTHORITY

    private fun defaultDocumentId(folderName: String): String =
        "primary:${Environment.DIRECTORY_DOCUMENTS}/$folderName"

    fun hasSafTree(context: Context, treeUriString: String): Boolean {
        if (treeUriString.isBlank()) return false
        val treeUri = runCatching { Uri.parse(treeUriString) }.getOrNull() ?: return false
        if (!isGranted(context, treeUri)) return false
        return runCatching {
            val docId = DocumentsContract.getTreeDocumentId(treeUri)
            val rootDoc = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId)
            context.contentResolver.query(
                rootDoc,
                arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                null,
                null,
                null
            )?.use { it.moveToFirst() } == true
        }.getOrDefault(false)
    }

    private fun isGranted(context: Context, treeUri: Uri): Boolean =
        context.contentResolver.persistedUriPermissions.any { it.uri == treeUri && it.isReadPermission && it.isWritePermission }

    fun startWatch(context: Context, onChanged: () -> Unit) {
        stopWatch(context)
        val contentObserver = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                onChanged()
            }
        }
        runCatching {
            context.contentResolver.registerContentObserver(
                MediaStore.Files.getContentUri("external"),
                true,
                contentObserver
            )
            observer = contentObserver
        }
    }

    fun stopWatch(context: Context) {
        observer?.let {
            runCatching { context.contentResolver.unregisterContentObserver(it) }
            observer = null
        }
        synchronized(loadingWatches) { loadingWatches.keys.toList() }.forEach { stopLoadingWatch(it) }
    }

    fun stopLoadingWatch(treeUri: Uri) {
        synchronized(loadingWatches) { loadingWatches.remove(treeUri) }?.forEach { it.close() }
    }

    private fun keepLoadingWatches(context: Context, treeUri: Uri, watches: List<AutoCloseable>) {
        synchronized(loadingWatches) { if (watches.isEmpty()) loadingWatches.remove(treeUri) else loadingWatches.put(treeUri, watches) }?.forEach { it.close() }
        if (watches.isNotEmpty() && !isGranted(context, treeUri)) stopLoadingWatch(treeUri)
    }

    private fun watchLoading(resolver: ContentResolver, childrenUri: Uri): AutoCloseable? {
        val observer = observer ?: return null
        val client = resolver.acquireUnstableContentProviderClient(childrenUri) ?: return null
        return try {
            val cursor = client.query(childrenUri, arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID), null, null, null)
            cursor?.registerContentObserver(observer)
            AutoCloseable {
                runCatching { cursor?.close() }
                client.close()
            }
        } catch (error: Exception) {
            client.close()
            throw error
        }
    }

    fun list(context: Context, folderName: String, treeUriString: String?): Array<String> {
        return try {
            val rows = if (!treeUriString.isNullOrBlank()) {
                listSaf(context, Uri.parse(treeUriString))
            } else {
                listMediaStore(context, folderName)
            }
            rows.toTypedArray()
        } catch (error: Exception) {
            arrayOf(formatError(error))
        }
    }

    fun writeFromFile(
        context: Context,
        folderName: String,
        treeUriString: String?,
        relPath: String,
        tempPath: String,
        noReplace: Boolean
    ): String {
        return try {
            val source = File(tempPath)
            if (!source.isFile) return "E:IO:Staged package is missing"
            if (!treeUriString.isNullOrBlank()) {
                writeSaf(context, Uri.parse(treeUriString), relPath, source, noReplace)
            } else {
                writeMediaStore(context, folderName, relPath, source, noReplace)
            }
        } catch (error: Exception) {
            formatError(error)
        }
    }

    fun rename(
        context: Context,
        folderName: String,
        treeUriString: String?,
        fromRel: String,
        toRel: String,
        noReplace: Boolean
    ): String {
        return try {
            if (!treeUriString.isNullOrBlank()) {
                renameSaf(context, Uri.parse(treeUriString), fromRel, toRel, noReplace)
            } else {
                renameMediaStore(context, folderName, fromRel, toRel, noReplace)
            }
            "OK"
        } catch (error: Exception) {
            formatError(error)
        }
    }

    fun remove(
        context: Context,
        folderName: String,
        treeUriString: String?,
        relPath: String,
        recursive: Boolean
    ): String {
        return try {
            if (!treeUriString.isNullOrBlank()) {
                removeSaf(context, Uri.parse(treeUriString), relPath, recursive)
            } else {
                removeMediaStore(context, folderName, relPath, recursive)
            }
            "OK"
        } catch (error: Exception) {
            formatError(error)
        }
    }

    fun mkdir(
        context: Context,
        folderName: String,
        treeUriString: String?,
        relPath: String
    ): String {
        return try {
            if (!treeUriString.isNullOrBlank()) {
                val treeUri = Uri.parse(treeUriString)
                val rootId = DocumentsContract.getTreeDocumentId(treeUri)
                ensureSafDir(context, treeUri, rootId, relPath.split('/').filter { it.isNotEmpty() })
            }
            "OK"
        } catch (error: Exception) {
            formatError(error)
        }
    }

    private fun baseMediaRelPath(folderName: String): String =
        "${Environment.DIRECTORY_DOCUMENTS}/$folderName/"

    private fun mediaStoreDirAndLeaf(folderName: String, relPath: String): Pair<String, String> {
        val clean = relPath.trim('/')
        val slash = clean.lastIndexOf('/')
        return if (slash < 0) {
            baseMediaRelPath(folderName) to clean
        } else {
            "${baseMediaRelPath(folderName)}${clean.substring(0, slash)}/" to clean.substring(slash + 1)
        }
    }

    private fun listMediaStore(context: Context, folderName: String): List<String> {
        val resolver = context.contentResolver
        val base = baseMediaRelPath(folderName)
        val collection = MediaStore.Files.getContentUri("external")
        val projection = arrayOf(
            MediaStore.Files.FileColumns._ID,
            MediaStore.Files.FileColumns.DISPLAY_NAME,
            MediaStore.Files.FileColumns.RELATIVE_PATH,
            MediaStore.Files.FileColumns.SIZE,
            MediaStore.Files.FileColumns.DATE_MODIFIED
        )
        val selection = "${MediaStore.Files.FileColumns.RELATIVE_PATH} LIKE ? ESCAPE '\\' AND ${MediaStore.Files.FileColumns.IS_PENDING} = 0"
        val args = arrayOf(likePrefix(base))
        val out = ArrayList<String>()
        val stacks = LinkedHashSet<String>()
        query(resolver, collection, projection, selection, args).use { cursor ->
            val idIdx = cursor.getColumnIndexOrThrow(MediaStore.Files.FileColumns._ID)
            val nameIdx = cursor.getColumnIndexOrThrow(MediaStore.Files.FileColumns.DISPLAY_NAME)
            val relIdx = cursor.getColumnIndexOrThrow(MediaStore.Files.FileColumns.RELATIVE_PATH)
            val sizeIdx = cursor.getColumnIndexOrThrow(MediaStore.Files.FileColumns.SIZE)
            val modIdx = cursor.getColumnIndexOrThrow(MediaStore.Files.FileColumns.DATE_MODIFIED)
            while (cursor.moveToNext()) {
                val id = cursor.getLong(idIdx)
                val name = cursor.getString(nameIdx) ?: continue
                val relDir = cursor.getString(relIdx) ?: continue
                if (!relDir.startsWith(base)) continue
                val sub = relDir.removePrefix(base).trim('/')
                val segments = if (sub.isEmpty()) emptyList() else sub.split('/')
                if (segments.size > MAX_FOLDER_DEPTH || segments.any { it.startsWith('.') }) continue
                if (sub.isNotEmpty() && sub !in stacks && stacks.size >= MAX_LISTED_FOLDERS) continue
                for (depth in 1..segments.size) {
                    val dir = segments.subList(0, depth).joinToString("/")
                    if (stacks.add(dir)) out += "D\t$dir\t0\t0\t"
                }
                val relPath = if (sub.isEmpty()) name else "$sub/$name"
                val size = cursor.getLong(sizeIdx).coerceAtLeast(0L)
                val modifiedMs = cursor.getLong(modIdx).coerceAtLeast(0L) * 1000L
                val uri = ContentUris.withAppendedId(collection, id).toString()
                out += "F\t$relPath\t$size\t$modifiedMs\t$uri"
            }
        }
        return out
    }

    private fun findMediaStoreUri(context: Context, folderName: String, relPath: String): Uri? {
        val (dir, leaf) = mediaStoreDirAndLeaf(folderName, relPath)
        val collection = MediaStore.Files.getContentUri("external")
        val projection = arrayOf(MediaStore.Files.FileColumns._ID)
        val selection = "${MediaStore.Files.FileColumns.RELATIVE_PATH} = ? AND ${MediaStore.Files.FileColumns.DISPLAY_NAME} = ?"
        return query(context.contentResolver, collection, projection, selection, arrayOf(dir, leaf)).use { cursor ->
            if (cursor.moveToFirst()) ContentUris.withAppendedId(collection, cursor.getLong(0)) else null
        }
    }

    private fun copyStream(source: File, out: OutputStream) {
        val buf = ByteArray(65536)
        FileInputStream(source).use { input ->
            while (true) {
                val read = input.read(buf)
                if (read < 0) break
                out.write(buf, 0, read)
            }
        }
        out.flush()
    }

    private fun writeUriFully(resolver: ContentResolver, uri: Uri, source: File) {
        val pfd = runCatching { resolver.openFileDescriptor(uri, "wt") }.getOrNull()
        if (pfd != null) {
            pfd.use { descriptor ->
                FileOutputStream(descriptor.fileDescriptor).use { out ->
                    copyStream(source, out)
                    descriptor.fileDescriptor.sync()
                }
            }
            return
        }
        resolver.openOutputStream(uri, "wt")?.use { out ->
            copyStream(source, out)
        } ?: throw IOException("Could not open output stream")
    }

    private fun queryDisplayName(context: Context, uri: Uri): String? =
        runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
                if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getString(0)?.takeIf { it.isNotBlank() } else null
            }
        }.getOrNull()

    private fun writeMediaStore(
        context: Context,
        folderName: String,
        relPath: String,
        source: File,
        noReplace: Boolean
    ): String {
        val resolver = context.contentResolver
        val existing = findMediaStoreUri(context, folderName, relPath)
        if (noReplace && existing != null) return "E:ALREADY_EXISTS:$relPath"
        val collection = MediaStore.Files.getContentUri("external")
        val (dir, leaf) = mediaStoreDirAndLeaf(folderName, relPath)
        val targetUri: Uri
        val createdNew: Boolean
        if (existing != null) {
            targetUri = existing
            createdNew = false
        } else {
            val values = ContentValues().apply {
                put(MediaStore.Files.FileColumns.DISPLAY_NAME, leaf)
                put(MediaStore.Files.FileColumns.MIME_TYPE, MIME_CAPY)
                put(MediaStore.Files.FileColumns.RELATIVE_PATH, dir)
                put(MediaStore.Files.FileColumns.IS_PENDING, 1)
            }
            targetUri = resolver.insert(collection, values)
                ?: return "E:UNREACHABLE:Could not create $relPath"
            createdNew = true
        }
        try {
            writeUriFully(resolver, targetUri, source)
            if (createdNew) {
                val publish = ContentValues().apply { put(MediaStore.Files.FileColumns.IS_PENDING, 0) }
                resolver.update(targetUri, publish, null, null)
            }
        } catch (error: Exception) {
            if (createdNew) runCatching { resolver.delete(targetUri, null, null) }
            throw error
        }
        val actualName = queryDisplayName(context, targetUri) ?: leaf
        val size = source.length()
        val modifiedMs = System.currentTimeMillis()
        return "OK\t$size\t$modifiedMs\t$targetUri\t$actualName"
    }

    private fun renameMediaStore(
        context: Context,
        folderName: String,
        fromRel: String,
        toRel: String,
        noReplace: Boolean
    ) {
        val resolver = context.contentResolver
        val fileUri = findMediaStoreUri(context, folderName, fromRel)
        if (fileUri != null) {
            if (noReplace && findMediaStoreUri(context, folderName, toRel) != null) {
                throw BridgeException("ALREADY_EXISTS", toRel)
            }
            val (destDir, destLeaf) = mediaStoreDirAndLeaf(folderName, toRel)
            val values = ContentValues().apply {
                put(MediaStore.Files.FileColumns.RELATIVE_PATH, destDir)
                put(MediaStore.Files.FileColumns.DISPLAY_NAME, destLeaf)
            }
            val updated = resolver.update(fileUri, values, null, null)
            if (updated <= 0) throw IOException("Could not move $fromRel")
            return
        }
        val base = baseMediaRelPath(folderName)
        val oldDir = "$base${fromRel.trim('/')}/"
        val newDir = "$base${toRel.trim('/')}/"
        val collection = MediaStore.Files.getContentUri("external")
        val moves = ArrayList<Pair<Long, String>>()
        query(
            resolver,
            collection,
            arrayOf(MediaStore.Files.FileColumns._ID, MediaStore.Files.FileColumns.RELATIVE_PATH),
            "${MediaStore.Files.FileColumns.RELATIVE_PATH} LIKE ? ESCAPE '\\'",
            arrayOf(likePrefix(oldDir))
        ).use { cursor ->
            while (cursor.moveToNext()) {
                val relDir = cursor.getString(1) ?: continue
                if (relDir.startsWith(oldDir)) moves += cursor.getLong(0) to newDir + relDir.substring(oldDir.length)
            }
        }
        for ((id, relDir) in moves) {
            val uri = ContentUris.withAppendedId(collection, id)
            val values = ContentValues().apply {
                put(MediaStore.Files.FileColumns.RELATIVE_PATH, relDir)
            }
            resolver.update(uri, values, null, null)
        }
    }

    private fun removeMediaStore(
        context: Context,
        folderName: String,
        relPath: String,
        recursive: Boolean
    ) {
        val resolver = context.contentResolver
        val fileUri = findMediaStoreUri(context, folderName, relPath)
        if (fileUri != null) {
            resolver.delete(fileUri, null, null)
            return
        }
        if (recursive) {
            val dir = "${baseMediaRelPath(folderName)}${relPath.trim('/')}/"
            val collection = MediaStore.Files.getContentUri("external")
            resolver.delete(
                collection,
                "${MediaStore.Files.FileColumns.RELATIVE_PATH} LIKE ? ESCAPE '\\'",
                arrayOf(likePrefix(dir))
            )
        }
    }

    private data class SafChild(
        val docId: String,
        val name: String,
        val mime: String,
        val size: Long,
        val modifiedMs: Long
    )

    private enum class SafAnswer { WHOLE, REMARK, UNFINISHED }

    private class SafListing(private val children: List<SafChild>, val answer: SafAnswer, val loading: Boolean) {
        fun soFar(): List<SafChild> = children

        fun settled(): List<SafChild> =
            if (answer == SafAnswer.UNFINISHED) throw BridgeException("UNREACHABLE", "The folder is still loading") else children

        fun whole(): List<SafChild> =
            if (answer != SafAnswer.WHOLE) throw BridgeException("UNREACHABLE", "The folder isn't listed completely") else children

        fun find(name: String): SafChild? = child(name).also { if (it == null) whole() }

        fun taken(name: String): SafChild? = child(name).also { if (it == null) settled() }

        private fun child(name: String) = children.firstOrNull { it.name == name }
    }

    private fun query(
        resolver: ContentResolver,
        uri: Uri,
        projection: Array<String>,
        selection: String? = null,
        args: Array<String>? = null
    ): Cursor = resolver.query(uri, projection, selection, args, null)
        ?: throw BridgeException("UNREACHABLE", "The folder gave no answer")

    private fun querySafChildren(context: Context, treeUri: Uri, parentDocId: String): SafListing {
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED
        )
        val out = ArrayList<SafChild>()
        return query(context.contentResolver, childrenUri, projection).use { cursor ->
            val idIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            val nameIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
            val mimeIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_MIME_TYPE)
            val sizeIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_SIZE)
            val modIdx = cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
            while (cursor.moveToNext()) {
                val id = cursor.getString(idIdx) ?: continue
                val name = cursor.getString(nameIdx) ?: continue
                val mime = cursor.getString(mimeIdx) ?: ""
                val size = if (cursor.isNull(sizeIdx)) 0L else cursor.getLong(sizeIdx).coerceAtLeast(0L)
                val mod = if (cursor.isNull(modIdx)) 0L else cursor.getLong(modIdx).coerceAtLeast(0L)
                out += SafChild(id, name, mime, size, mod)
            }
            val loading = cursor.extras.getBoolean(DocumentsContract.EXTRA_LOADING)
            val answer = when {
                loading || cursor.extras.getString(DocumentsContract.EXTRA_ERROR) != null -> SafAnswer.UNFINISHED
                cursor.extras.getString(DocumentsContract.EXTRA_INFO) != null -> SafAnswer.REMARK
                else -> SafAnswer.WHOLE
            }
            SafListing(out, answer, loading)
        }
    }

    private fun listWatched(context: Context, treeUri: Uri, dirId: String, watches: MutableList<AutoCloseable>): SafListing {
        val listing = querySafChildren(context, treeUri, dirId)
        if (!listing.loading) return listing
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, dirId)
        watches += watchLoading(context.contentResolver, childrenUri) ?: return listing
        return querySafChildren(context, treeUri, dirId).also { if (!it.loading) watches.removeAt(watches.lastIndex).close() }
    }

    private fun recoverSafDir(context: Context, treeUri: Uri, dirId: String) {
        synchronized(safWriteLock) {
            val resolver = context.contentResolver
            val listing = querySafChildren(context, treeUri, dirId)
            if (listing.answer == SafAnswer.UNFINISHED) return
            val plan = planSafDirRecovery(
                listing.settled().map { SafRecoveryEntry(it.docId, it.name, it.mime == MIME_DIR, it.modifiedMs) },
                System.currentTimeMillis()
            )
            for (action in plan) {
                when (action) {
                    is SafRecoveryAction.Delete -> {
                        val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, action.docId)
                        runCatching { DocumentsContract.deleteDocument(resolver, uri) }
                    }
                    is SafRecoveryAction.Restore -> {
                        val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, action.docId)
                        runCatching { DocumentsContract.renameDocument(resolver, uri, action.targetName) }
                    }
                }
            }
        }
    }

    private fun listSaf(context: Context, treeUri: Uri): List<String> {
        val watches = ArrayList<AutoCloseable>()
        try {
            val rows = listSaf(context, treeUri, watches)
            keepLoadingWatches(context, treeUri, watches)
            return rows
        } catch (error: Exception) {
            watches.forEach { it.close() }
            stopLoadingWatch(treeUri)
            throw error
        }
    }

    private fun listSaf(context: Context, treeUri: Uri, watches: MutableList<AutoCloseable>): List<String> {
        val out = ArrayList<String>()
        val queue = ArrayDeque<Triple<String, String, Int>>()
        queue.add(Triple("", DocumentsContract.getTreeDocumentId(treeUri), 0))
        var walked = 0
        var answer = SafAnswer.WHOLE
        while (queue.isNotEmpty()) {
            val (dir, dirId, depth) = queue.removeFirst()
            val listing = try {
                recoverSafDir(context, treeUri, dirId)
                listWatched(context, treeUri, dirId, watches)
            } catch (error: Exception) {
                if (depth == 0) throw error
                SafListing(emptyList(), SafAnswer.UNFINISHED, loading = false)
            }
            answer = maxOf(answer, listing.answer)
            for (child in listing.soFar()) {
                if (child.name.startsWith(SAF_TEMP_PREFIX)) continue
                val path = if (dir.isEmpty()) child.name else "$dir/${child.name}"
                val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, child.docId).toString()
                if (child.mime != MIME_DIR) {
                    out += "F\t$path\t${child.size}\t${child.modifiedMs}\t$docUri"
                    continue
                }
                out += "D\t$path\t0\t0\t$docUri"
                val listed = !child.name.startsWith('.') || (depth == 0 && child.name == GALLERY_TRASH_DIR)
                if (listed && depth < MAX_FOLDER_DEPTH && walked < MAX_LISTED_FOLDERS) {
                    walked++
                    queue.add(Triple(path, child.docId, depth + 1))
                }
            }
        }
        if (answer != SafAnswer.WHOLE) out += answer.name
        return out
    }

    private fun findSafChild(context: Context, treeUri: Uri, parentDocId: String, name: String): SafChild? =
        querySafChildren(context, treeUri, parentDocId).find(name)

    private fun takenSafChild(context: Context, treeUri: Uri, parentDocId: String, name: String): SafChild? =
        querySafChildren(context, treeUri, parentDocId).taken(name)

    private fun ensureSafDir(context: Context, treeUri: Uri, rootId: String, segments: List<String>): String {
        var current = rootId
        for (segment in segments) {
            val existing = takenSafChild(context, treeUri, current, segment)
            if (existing != null && existing.mime == MIME_DIR) {
                current = existing.docId
            } else {
                val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, current)
                val created = DocumentsContract.createDocument(context.contentResolver, parentUri, MIME_DIR, segment)
                    ?: throw IOException("Could not create folder $segment")
                current = DocumentsContract.getDocumentId(created)
            }
        }
        return current
    }

    private fun resolveSafParentAndLeaf(
        context: Context,
        treeUri: Uri,
        relPath: String,
        createDirs: Boolean
    ): Pair<String, String>? {
        val parts = relPath.split('/').filter { it.isNotEmpty() }
        if (parts.isEmpty()) return null
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val dirs = parts.dropLast(1)
        val parentId = if (createDirs) {
            ensureSafDir(context, treeUri, rootId, dirs)
        } else {
            var current = rootId
            for (dir in dirs) {
                val found = findSafChild(context, treeUri, current, dir) ?: return null
                if (found.mime != MIME_DIR) return null
                current = found.docId
            }
            current
        }
        return parentId to parts.last()
    }

    private fun writeSaf(
        context: Context,
        treeUri: Uri,
        relPath: String,
        source: File,
        noReplace: Boolean
    ): String {
        val resolver = context.contentResolver
        val (parentId, leaf) = resolveSafParentAndLeaf(context, treeUri, relPath, true)
            ?: return "E:INVALID:$relPath"
        recoverSafDir(context, treeUri, parentId)
        val initialExisting = takenSafChild(context, treeUri, parentId, leaf)
        if (noReplace && initialExisting != null) return "E:ALREADY_EXISTS:$relPath"
        val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentId)
        val tempName = "$SAF_TEMP_PREFIX${System.nanoTime()}-${tempSeq.incrementAndGet()}.capy"
        val tempUri = DocumentsContract.createDocument(resolver, parentUri, MIME_CAPY, tempName)
            ?: return "E:UNREACHABLE:Could not create $relPath"
        var published = false
        val finalUri = try {
            writeUriFully(resolver, tempUri, source)
            synchronized(safWriteLock) {
                val currentExisting = takenSafChild(context, treeUri, parentId, leaf)
                if (noReplace && currentExisting != null) {
                    throw BridgeException("ALREADY_EXISTS", relPath)
                }
                if (currentExisting != null) {
                    val backupName = "$SAF_BACKUP_PREFIX$leaf"
                    querySafChildren(context, treeUri, parentId).soFar().firstOrNull { it.name == backupName }?.let { stale ->
                        val staleUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, stale.docId)
                        runCatching { DocumentsContract.deleteDocument(resolver, staleUri) }
                    }
                    val existingUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentExisting.docId)
                    val backupUri = DocumentsContract.renameDocument(resolver, existingUri, backupName)
                        ?: throw IOException("Could not prepare replacement for $relPath")
                    val committed = try {
                        DocumentsContract.renameDocument(resolver, tempUri, leaf)
                            ?: throw IOException("Could not publish $relPath")
                    } catch (error: Exception) {
                        runCatching { DocumentsContract.renameDocument(resolver, backupUri, leaf) }
                        throw error
                    }
                    published = true
                    runCatching { DocumentsContract.deleteDocument(resolver, backupUri) }
                    committed
                } else {
                    val committed = DocumentsContract.renameDocument(resolver, tempUri, leaf)
                        ?: throw IOException("Could not publish $relPath")
                    published = true
                    committed
                }
            }
        } catch (error: Exception) {
            if (!published) runCatching { DocumentsContract.deleteDocument(resolver, tempUri) }
            throw error
        }
        val actualName = queryDisplayName(context, finalUri) ?: leaf
        val size = source.length()
        val modifiedMs = System.currentTimeMillis()
        return "OK\t$size\t$modifiedMs\t$finalUri\t$actualName"
    }

    private fun renameSaf(
        context: Context,
        treeUri: Uri,
        fromRel: String,
        toRel: String,
        noReplace: Boolean
    ) {
        val (fromParentId, fromLeaf) = resolveSafParentAndLeaf(context, treeUri, fromRel, false)
            ?: throw BridgeException("NOT_FOUND", fromRel)
        val src = findSafChild(context, treeUri, fromParentId, fromLeaf)
            ?: throw BridgeException("NOT_FOUND", fromRel)
        val (toParentId, toLeaf) = resolveSafParentAndLeaf(context, treeUri, toRel, true)
            ?: throw IOException("Invalid destination $toRel")
        if (noReplace && takenSafChild(context, treeUri, toParentId, toLeaf) != null) {
            throw BridgeException("ALREADY_EXISTS", toRel)
        }
        val srcUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, src.docId)
        if (fromParentId == toParentId) {
            DocumentsContract.renameDocument(context.contentResolver, srcUri, toLeaf)
                ?: throw IOException("Could not rename $fromRel")
        } else {
            val srcParentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, fromParentId)
            val dstParentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, toParentId)
            val moved = DocumentsContract.moveDocument(context.contentResolver, srcUri, srcParentUri, dstParentUri)
                ?: throw IOException("Could not move $fromRel")
            if (fromLeaf != toLeaf) {
                DocumentsContract.renameDocument(context.contentResolver, moved, toLeaf)
            }
        }
    }

    private fun removeSaf(context: Context, treeUri: Uri, relPath: String, recursive: Boolean) {
        val (parentId, leaf) = resolveSafParentAndLeaf(context, treeUri, relPath, false) ?: return
        val found = findSafChild(context, treeUri, parentId, leaf) ?: return
        if (found.mime == MIME_DIR && !recursive) {
            recoverSafDir(context, treeUri, found.docId)
            if (querySafChildren(context, treeUri, found.docId).whole().isNotEmpty()) {
                throw IOException("Directory is not empty: $relPath")
            }
        }
        val uri = DocumentsContract.buildDocumentUriUsingTree(treeUri, found.docId)
        DocumentsContract.deleteDocument(context.contentResolver, uri)
    }

    private class BridgeException(val code: String, message: String) : IOException(message)

    private fun formatError(error: Exception): String {
        val detail = error.message ?: error.javaClass.simpleName
        val lower = detail.lowercase()
        return when {
            error is BridgeException -> "E:${error.code}:$detail"
            error is java.io.FileNotFoundException || error is SecurityException -> "E:UNREACHABLE:$detail"
            lower.contains("enospc") || lower.contains("no space") -> "E:DISK_FULL:$detail"
            lower.contains("read-only") || lower.contains("erofs") -> "E:READ_ONLY:$detail"
            else -> "E:IO:$detail"
        }
    }
}

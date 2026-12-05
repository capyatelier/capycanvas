package art.capycanvas

import android.app.Application
import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.provider.DocumentsContract
import android.system.Os
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.Image
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.*
import org.json.JSONObject
import org.json.JSONTokener
import java.io.File

private fun exportFileType(format: String?) = when (format) {
    "Exr" -> "image/x-exr" to listOf("exr")
    "Tiff" -> "image/tiff" to listOf("tif", "tiff")
    "Jpeg", "JpegHdr", "JpegHdrMapped" -> "image/jpeg" to listOf("jpg", "jpeg")
    "AvifHdr", "AvifHdrMapped" -> "image/avif" to listOf("avif")
    "Webp" -> "image/webp" to listOf("webp")
    else -> "image/png" to listOf("png")
}

internal data class DocumentPicker(val request: JSONObject, val epoch: Long, val revision: Long, var launched: Boolean = false)

/** SAF owns locations; the shared session owns dirty checkpoints and close policy. */
internal class DocumentController(private val host: CanvasHost, private val application: Application) {
    private val actionFailed get() = host.bootstrap!!.getString("action_failed")
    private suspend fun deliveryMessage(type: String, vararg arguments: Pair<String, Any?>): String =
        JSONTokener(host.withNative { Native.query(it, obj("type" to "document_delivery_message", "message" to obj("type" to type, *arguments)).toString()) }).nextValue() as String
    val images = ImageImportController(host, application)
    val clipboard = ClipboardController(host, application)
    companion object {
        // JNI integration tests own private file descriptors. SAF UI has a
        // separate end-to-end test and must not race those native job owners.
        @Volatile internal var nativeFileJobsForTest = false
    }
    var picker by mutableStateOf<DocumentPicker?>(null)
        private set
    var lookupLocation:Uri?=null
        private set
    var working by mutableStateOf(false)
        private set
    var exportRequest by mutableStateOf<JSONObject?>(null)
        private set
    private var exportRecipe: JSONObject? = null
    private var exportRemember: JSONObject? = null
    var profilePrompt by mutableStateOf<JSONObject?>(null)
        private set
    var packagePrompt by mutableStateOf<JSONObject?>(null)
        private set
    var packagePreview by mutableStateOf<android.graphics.Bitmap?>(null)
        private set
    var packageCopying by mutableStateOf(false)
        private set
    private var packageDecision: CompletableDeferred<Pair<Uri,Boolean>?>? = null
    fun choosePackageCopy(uri: Uri?, preview: Boolean = false) { packageDecision?.complete(uri?.let {it to preview}) }
    suspend fun showPackage(task: Long, original: Uri?, beforeShow: () -> Unit = {}): Boolean {
        val summary = withContext(Dispatchers.IO) { Native.projectPackagePrompt(task) }
        if (summary == "null") return false
        val preview = withContext(Dispatchers.IO) {
            val pixels = Native.projectPackagePreview(task)
            val extent = JSONObject(summary).optJSONArray("extent")
            if (pixels.isEmpty() || extent == null) null else android.graphics.Bitmap.createBitmap(pixels,extent.getInt(0),extent.getInt(1),android.graphics.Bitmap.Config.ARGB_8888)
        }
        val decision = CompletableDeferred<Pair<Uri,Boolean>?>()
        packageDecision = decision
        exportCancelled = false
        beforeShow()
        packagePreview = preview
        packagePrompt = JSONObject(summary)
        var spool: File? = null
        try {
            val (uri, previewOnly) = decision.await() ?: return true
            packageCopying = true
            if (previewOnly && original != null && withContext(Dispatchers.IO) { sameDestination(original, uri) }) {
                error(JSONObject(summary).getString("destination_error"))
            }
            spool = withContext(Dispatchers.IO) {host.storage.temporaryFile("capy-package-",if(previewOnly)".png" else ".capy")}
            withContext(Dispatchers.IO) {
                Native.projectPackageWrite(task,ParcelFileDescriptor.open(spool,ParcelFileDescriptor.MODE_READ_WRITE).detachFd(),previewOnly)
                if (exportCancelled) throw CancellationException("Drawing copy cancelled")
                application.contentResolver.openOutputStream(uri,"wt")?.use {out ->
                    spool!!.inputStream().use {it.copyTo(out)};out.flush()
                } ?: error("The selected file cannot be written")
            }
        } finally {
            packagePrompt = null; packagePreview = null; packageDecision = null; packageCopying = false
            withContext(NonCancellable + Dispatchers.IO) {spool?.delete()}
        }
        return true
    }
    fun observeDestination(uri: String?, task: Long = 0): String = uri?.let {
        runCatching {application.contentResolver.openFileDescriptor(Uri.parse(it),"r")?.use {fd -> if(task == 0L)Native.sessionFingerprint(fd.detachFd()) else Native.sessionObserve(task,fd.detachFd())}}.getOrNull()
    } ?: "null"
    private fun sameDestination(original: Uri, destination: Uri): Boolean {
        if (original.normalizeScheme() == destination.normalizeScheme()) return true
        if (original.scheme == "file" && destination.scheme == "file") {
            return runCatching { java.nio.file.Files.isSameFile(File(original.path!!).toPath(), File(destination.path!!).toPath()) }.getOrDefault(false)
        }
        if (original.authority == destination.authority &&
            DocumentsContract.isDocumentUri(application, original) && DocumentsContract.isDocumentUri(application, destination) &&
            DocumentsContract.getDocumentId(original) == DocumentsContract.getDocumentId(destination)) return true
        return runCatching {
            application.contentResolver.openFileDescriptor(original, "r")?.use { source ->
                application.contentResolver.openFileDescriptor(destination, "r")?.use { target ->
                    val a = Os.fstat(source.fileDescriptor); val b = Os.fstat(target.fileDescriptor)
                    a.st_dev == b.st_dev && a.st_ino == b.st_ino
                } ?: false
            } ?: false
        }.getOrDefault(false)
    }
    private var profileDecision: CompletableDeferred<JSONObject?>? = null
    fun chooseProfile(value: JSONObject?) { profileDecision?.complete(value); profilePrompt = null }
    var opening by mutableStateOf(false)
        private set
    var exporting by mutableStateOf(false)
        private set
    var publishing by mutableStateOf(false)
        private set
    var exportCancelled by mutableStateOf(false)
        private set
    private var exportControl = 0L
    fun cancelExport() {
        if ((exporting || opening) && !publishing) { exportCancelled = true; profileDecision?.complete(null); packageDecision?.complete(null); if (exportControl != 0L) Native.captureCancel(exportControl) }
    }
    private var activeId: Pair<Long, Int>? = null
    private val queuedOpen = java.util.ArrayDeque<Uri>()
    private var batchRelease:(()->Unit)?=null
    fun openUris(uris:List<Uri>,flags:Int=0,release:(()->Unit)?=null):Boolean {
        if(uris.isEmpty()||picker!=null){release?.invoke();return false}
        val pending=working||!queuedOpen.isEmpty()
        queuedOpen.addAll(uris)
        val previous=batchRelease
        batchRelease=when { previous==null->release;release==null->previous;else->{ {previous();release()} } }
        for(uri in uris)if(flags and Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION!=0)try{application.contentResolver.takePersistableUriPermission(uri,flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION))}catch(_:SecurityException){}
        if(!pending)host.viewModelScope.launch { requestQueuedOpen() }
        return true
    }
    private suspend fun requestQueuedOpen() {
        try {
            withTimeout(120_000) {
                while (host.workspaceManager?.let { it.optBoolean("ready") && !it.optBoolean("busy") && !it.optBoolean("owner_lost") } != true ||
                    host.snapshot?.getJSONObject("state")?.array("commands")?.objects()?.any { it.getString("id") == "open_document" && it.getBoolean("enabled") } != true) delay(50)
            }
            host.withNative { Native.dispatch(it, obj("type" to "invoke", "command" to "open_document").toString()) }
            host.documentChanged()
        } catch (e: Exception) {
            queuedOpen.clear(); batchRelease?.invoke(); batchRelease = null
            host.reportActionError(e.message ?: actionFailed)
        }
    }
    fun acceptsDrop(event:android.view.DragEvent)=event.localState==null&&!working&&picker==null&&!host.drawingTabs.switching&&event.clipDescription?.let{it.hasMimeType("image/*")||it.hasMimeType("application/octet-stream")||it.hasMimeType("application/vnd.capycanvas")||it.hasMimeType("text/uri-list")}==true
    fun drop(activity:Activity,event:android.view.DragEvent):Boolean {
        if(!acceptsDrop(event))return false
        val permission=activity.requestDragAndDropPermissions(event)
        val uris=event.clipData?.let{clip->(0 until clip.itemCount).mapNotNull{clip.getItemAt(it).uri?.takeIf(Uri::fromContentProvider)}}.orEmpty()
        return openUris(uris,release={permission?.release()})
    }
    private var approval = 0L to 0L
    private var newDrawing: JSONObject? = null
    private var newDrawingShown = false
    fun observe(request: JSONObject?, file: JSONObject, screen: JSONObject?) {
        if ((BuildConfig.DEBUG || BuildConfig.WORKSPACE_BENCHMARK) && nativeFileJobsForTest) return
        val id = request?.getInt("id")
        val key = id?.let { file.optLong("epoch") to it }
        if (key == activeId) return
        activeId = key
        approval = file.optLong("epoch") to file.optLong("revision")
        if (request == null) return
        val document = request.getJSONObject("kind").getJSONObject("request")
        when (document.getString("type")) {
            "open" -> if (queuedOpen.isEmpty()) picker = DocumentPicker(request, approval.first, approval.second) else transfer(request, queuedOpen.removeFirst(), approval)
            "import_lookup" -> picker = DocumentPicker(request, approval.first, approval.second)
            "place" -> images.start(request, false)
            "paste" -> host.viewModelScope.launch { if (!clipboard.paste(request)) images.start(request, true) }
            "copy" -> clipboard.copy(request)
            "new" -> openNewDrawing(request, screen)
            "export" -> { exportRecipe = null;host.viewModelScope.launch {
                try {
                    if(host.proof.hasPending()) {
                        // No export capture has begun. Commit the panel draft
                        // while idle, then request options at its new revision.
                        val epoch=file.optLong("epoch")
                        finish(id!!,false)
                        try { host.proof.finishPending() } catch(e:Exception) {host.reportActionError(e.message?:actionFailed);return@launch}
                        if(host.snapshot?.objectOrNull("state")?.objectOrNull("document_file")?.optLong("epoch")==epoch)host.invoke(if(document.objectOrNull("repeat")!=null)"export_again" else "export_document")
                    } else {
                        val repeat=document.objectOrNull("repeat")
                        if(repeat==null)exportRequest=request else {
                            exportRecipe=repeat.getJSONObject("recipe")
                            val approved=approval
                            val uri=Uri.parse(repeat.getJSONObject("location").getString("uri"))
                            val writable=withContext(Dispatchers.IO) {runCatching {application.contentResolver.openFileDescriptor(uri,"rw")?.use {true} ?: false}.getOrDefault(false)}
                            if(writable)transfer(request,uri,approved) else picker=DocumentPicker(request,approved.first,approved.second)
                        }
                    }
                }
                catch(e:Exception){complete(id!!,false,e.message?:actionFailed)}
            } }
            "save" -> document.objectOrNull("location")?.let { transfer(request, Uri.parse(it.getString("uri")), approval) }
                ?: run { picker = DocumentPicker(request, approval.first, approval.second) }
        }
    }
    fun picked(uris: List<Uri>?, flags: Int = 0) {
        val pending = picker ?: return
        val isOpen = pending.request.getJSONObject("kind").getJSONObject("request").getString("type") == "open"
        if (isOpen && uris != null) queuedOpen.addAll(uris.drop(1))
        for (uri in uris.orEmpty()) {
            val grant=flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            if(grant!=0)try{application.contentResolver.takePersistableUriPermission(uri,grant)}catch(_:SecurityException){}
        }
        picked(uris?.firstOrNull(), flags)
    }
    fun picked(uri: Uri?, flags: Int = 0) {
        val pending = picker ?: return
        picker = null
        if (uri == null) { complete(pending.request.getInt("id"), false); return }
        if(pending.request.getJSONObject("kind").getJSONObject("request").getString("type")=="import_lookup")lookupLocation=uri
        val grant = flags and (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
        if (grant != 0) try { application.contentResolver.takePersistableUriPermission(uri, grant) } catch (_: SecurityException) { /* Some providers grant access only for this session. */ }
        transfer(pending.request, uri, pending.epoch to pending.revision)
    }
    fun pickerFailed(error: Exception) {
        val id = picker?.request?.getInt("id") ?: return
        picker = null; complete(id, false, error.message ?: actionFailed)
    }
    private fun openNewDrawing(request: JSONObject, screen: JSONObject?) {
        newDrawing = request; newDrawingShown = false
        host.viewModelScope.launch {
            try {
                host.withNative {
                    val untitled = JSONObject(Native.documentTabs(it, obj("op" to "view").toString())).getLong("upcoming_id")
                    Native.dispatch(it, obj("type" to "new_drawing", "action" to obj("op" to "open", "screen" to screen, "untitled" to untitled)).toString())
                }
                host.documentChanged()
            } catch (e: Exception) { newDrawing = null; finish(request.getInt("id"), false, e.message ?: actionFailed) }
        }
    }
    fun newDrawing(action: JSONObject) = host.viewModelScope.launch {
        try { host.withNative { Native.dispatch(it, obj("type" to "new_drawing", "action" to action).toString()) } }
        catch (e: Exception) { host.reportActionError(e.message ?: actionFailed) }
        host.documentChanged()
    }
    fun createNewDrawing() = host.viewModelScope.launch {
        val request = newDrawing ?: return@launch
        try { host.withNative { Native.dispatch(it, obj("type" to "new_drawing", "action" to obj("op" to "create")).toString()) } }
        catch (e: Exception) { host.reportActionError(e.message ?: actionFailed); host.documentChanged(); return@launch }
        newDrawing = null; newDrawingShown = false
        transfer(request, null, approval)
    }
    fun newDrawingShown(shown: Boolean) {
        val request = newDrawing ?: return
        if (shown) newDrawingShown = true
        else if (newDrawingShown) { newDrawing = null; newDrawingShown = false; complete(request.getInt("id"), false) }
    }
    fun chooseExport(recipe: JSONObject, remember: JSONObject) {
        val request = exportRequest ?: return
        exportRecipe = recipe; exportRemember = remember; exportRequest = null
        val document = request.getJSONObject("kind").getJSONObject("request")
        val extension = exportFileType(recipe.getString("format")).second.first()
        document.put("name", document.getString("name").substringBeforeLast('.') + "." + extension)
        picker = DocumentPicker(request, approval.first, approval.second)
    }
    fun exportMime() = exportFileType(exportRecipe?.getString("format")).first
    fun cancel(id: Int) { exportRequest = null; complete(id, false) }
    fun appearance(id: Int) { host.viewModelScope.launch {
        finish(id, false)
        host.withNative { Native.dispatch(it, obj("type" to "invoke", "command" to "soft_proof_setup").toString()) }
        host.documentChanged()
    } }
    fun close(id: Int, decision: String) {
        if(decision=="cancel")host.drawingTabs.cancelClose()
        host.viewModelScope.launch {
            try { host.withNative { Native.documentClose(it, id, JSONObject.quote(decision)) }; host.documentChanged() }
            catch (e: Exception) { host.reportActionError(e.message ?: actionFailed) }
        }
    }
    private fun complete(id: Int, success: Boolean, message: String? = null) {
        host.viewModelScope.launch { finish(id, success, message) }
    }
    private suspend fun finish(id: Int, success: Boolean, message: String? = null) {
        if(!success)host.drawingTabs.cancelClose()
        try { host.withNative { Native.documentComplete(it, id, success, message?.let(JSONObject::quote) ?: "null") }; host.documentChanged() }
        catch (e: Exception) { host.reportActionError(message ?: e.message ?: actionFailed) }
    }
    private fun transfer(request: JSONObject, uri: Uri?, approved: Pair<Long, Long>) {
        if (working) return
        working = true
        host.viewModelScope.launch {
            val id = request.getInt("id")
            val document = request.getJSONObject("kind").getJSONObject("request")
            val kind = document.getString("type")
            var transitioning=false
            var task = 0L
            var control = 0L
            var temporary: File? = null
            var failureName=uri?.lastPathSegment ?: document.optString("name",host.catalog.getJSONObject("document_delivery_copy").getString("untitled"))
            try {
                val location = if (uri == null) null else withContext(Dispatchers.IO) {
                    val name = application.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                        if (it.moveToFirst()) it.getString(0) else null
                    } ?: uri.lastPathSegment ?: document.optString("name", host.catalog.getJSONObject("document_delivery_copy").getString("untitled") + ".capy")
                    obj("uri" to uri.toString(), "name" to name)
                }
                if(location!=null)failureName=location.getString("name")
                if (kind == "export") {
                    val master = host.snapshot?.getJSONObject("state")?.getJSONObject("document_file")?.objectOrNull("location")?.optString("uri")
                    check(master==null||!withContext(Dispatchers.IO) {sameDestination(Uri.parse(master),uri!!)}) { host.catalog.getJSONObject("document_delivery_copy").getString("separate_copy") }
                    val extensions = exportFileType(exportRecipe?.getString("format")).second
                    if (location!!.getString("name").substringAfterLast('.').lowercase() !in extensions) error(deliveryMessage("export_extension", "extension" to extensions.first()))
                }
                if(kind=="export")host.withNative {Native.dispatch(it,obj("type" to "prepare_export","id" to id,"owner" to document.getLong("owner"),"recipe" to exportRecipe,"location" to location).toString())}
                if (kind in listOf("export", "open", "new")) { control = Native.captureControl(); exportControl = control; exportCancelled = false; publishing = false; exporting = kind == "export"; opening = !exporting }
                if (kind == "export") withTimeout(30_000) {
                    while (task == 0L) {
                        task = host.withNative { Native.projectExportTask(it, id, System.nanoTime(), control) }
                        if (task == 0L) { host.documentChanged(); delay(16) }
                    }
                } else task = host.withNative { Native.projectTask(it, id, location?.toString() ?: "null", approved.first, approved.second) }
                if (opening) Native.projectOpenControl(task, control)
                if (kind == "save" || kind == "export") {
                    val expectation = if(kind == "save") host.withNative { Native.sessionDestination(it) }.takeUnless { it == "null" }?.let(::JSONObject) else null
                    // Finish encoding before opening/truncating the destination.
                    temporary = withContext(Dispatchers.IO) { host.storage.temporaryFile("capy-save-", if (kind == "export") ".png" else ".capy") }
                    withContext(Dispatchers.IO) {
                        val fd = ParcelFileDescriptor.open(temporary, ParcelFileDescriptor.MODE_READ_WRITE).detachFd()
                        if (kind == "export") exportRecipe?.let { Native.projectExportOptions(task, it.toString()) }
                        Native.projectWork(task, fd, "")
                    }
                    if (kind == "export" && exportCancelled) { finish(id, false); return@launch }
                    if (kind == "export") publishing = true
                    val fingerprint = if(kind == "save")withContext(Dispatchers.IO) {
                        Native.sessionFingerprint(ParcelFileDescriptor.open(temporary, ParcelFileDescriptor.MODE_READ_ONLY).detachFd())
                    } else null
                    if(kind == "save")check(host.recovery.checkpointForSave()) {actionFailed}
                    withContext(Dispatchers.IO) {
                        if(expectation?.getJSONObject("location")?.getString("uri") == uri.toString()) {
                            val observed = observeDestination(uri.toString())
                            check(Native.sessionDestinationMatches(expectation.toString(), observed)) { host.catalog.getJSONObject("document_delivery_copy").getString("destination_changed") }
                        }
                        application.contentResolver.openOutputStream(uri!!, "wt")?.use { output ->
                            temporary!!.inputStream().use { it.copyTo(output) }; output.flush()
                        } ?: error(actionFailed)
                    }
                    if(kind == "save") {
                        host.withNative { Native.sessionCompleteSave(it, id, location!!.toString(), fingerprint!!) }
                        host.documentChanged()
                    } else finish(id, true)
                    if(kind=="export"&&document.objectOrNull("repeat")==null)try {
                        exportRemember?.let {ColorPreferencesStore.replace(application,it)}
                    }catch(e:Exception){host.reportActionError(deliveryMessage("export_preferences", "detail" to (e.message ?: actionFailed)))}
                    if (kind == "save") host.recovery.capture()
                } else {
                    val sourceFingerprint = if(kind == "open" && uri != null)withContext(Dispatchers.IO) {
                        runCatching { application.contentResolver.openFileDescriptor(uri, "r")?.let { Native.sessionFingerprint(it.detachFd()) } }.getOrNull()
                    } else null
                    withContext(Dispatchers.IO) {
                        val fd = if (uri == null) -1 else application.contentResolver.openFileDescriptor(uri, "r")?.detachFd() ?: error(actionFailed)
                        Native.projectWork(task, fd, host.storage.papers.path)
                    }
                    if (exportCancelled) { finish(id, false); return@launch }
                    if (showPackage(task, uri)) { finish(id, false); return@launch }
                    val prompt = withContext(Dispatchers.IO) { Native.projectProfilePrompt(task) }
                    if (prompt != "null") {
                        val decision = CompletableDeferred<JSONObject?>(); profileDecision = decision; profilePrompt = JSONObject(prompt)
                        val profile = try { decision.await() } finally { profileDecision = null; profilePrompt = null }
                        if (profile == null) { queuedOpen.clear(); finish(id, false); return@launch }
                        withContext(Dispatchers.IO) { Native.projectAssumeProfile(task, profile.toString()); Native.projectWork(task, -1, "") }
                    }
                    if (exportCancelled) { finish(id, false); return@launch }
                    if(kind=="new"||kind=="open") { host.drawingTabs.beforeAdopt(task); transitioning=true }
                    host.withNative { Native.projectAdopt(it, task, location?.toString() ?: "null") }
                    val adoptedDestination = host.withNative { Native.sessionDestination(it) }.takeUnless { it == "null" }?.let(::JSONObject)
                    if(sourceFingerprint != null && location != null && adoptedDestination?.getJSONObject("location")?.getString("uri") == uri.toString()) {
                        host.withNative { Native.sessionRecordDestination(it, location.toString(), sourceFingerprint) }
                    }
                    host.documentChanged()
                }
            } catch (e: CancellationException) {
                withContext(NonCancellable) { finish(id, false) }
                throw e
            } catch (e: Exception) {
                val message=if(exportCancelled)null else if(kind=="open") {
                    android.util.Log.e("CapyCanvas.Documents","File open failed",e)
                    JSONTokener(host.withNative{Native.query(it,obj("type" to "file_open_failure","name" to failureName).toString())}).nextValue() as String
                } else e.message ?: actionFailed
                finish(id, false, message)
            } finally {
                exportControl = 0; exporting = false; opening = false; publishing = false
                withContext(NonCancellable + Dispatchers.IO) { if (task != 0L) Native.projectFree(task); if (control != 0L) Native.captureFree(control); temporary?.delete() }
                if(transitioning)host.drawingTabs.afterAdopt()
                working = false
                if(exportCancelled)queuedOpen.clear()
                if(!queuedOpen.isEmpty())requestQueuedOpen() else {batchRelease?.invoke();batchRelease=null}
            }
        }
    }
}

@Composable internal fun DocumentRequests(host: CanvasHost) {
    val state = host.snapshot?.objectOrNull("state") ?: return
    ProofRequests(host,state)
    PaperRequests(host, state)
    val file = state.getJSONObject("document_file")
    val request = state.array("requests").objects().firstOrNull { it.getJSONObject("kind").getString("type") == "document" }
    val options = host.snapshot!!.getJSONObject("document_options")
    LaunchedEffect(host.snapshot?.optBoolean("brush_ready")) {
        if (host.snapshot?.optBoolean("brush_ready") == true) host.recovery.start()
    }
    val recovery = host.recovery
    val recoveryCopy = host.bootstrap!!.getJSONObject("recovery")
    val common = host.bootstrap!!.getJSONObject("common")
    recovery.choice?.let {choice ->
        val close={if(!recovery.working)recovery.choose(choice.key,"later")}
        DialogShell(host,if(recovery.working)host.bootstrap!!.getJSONObject("progress_dialog") else recoveryCopy.getJSONObject("dialog"),recoveryCopy.getString("title"),
            onCancel=close,tag="drawing-recovery",responses=listOf(
                DialogResponse(recoveryCopy.getString("later"),"recovery-later",enabled=!recovery.working,action=close),
                DialogResponse(recoveryCopy.getString("discard"),"discard-recovery",enabled=!recovery.working,destructive=true,action={recovery.choose(choice.key,"discard")}),
                DialogResponse(recoveryCopy.getString("restore"),"recover-drawing",accent=true,enabled=!recovery.working,action={recovery.choose(choice.key,"retry")})),
            body={Text(if(recovery.working)recoveryCopy.getString("restoring") else listOf(recoveryCopy.getString("explanation"),choice.cause).filter {it.isNotEmpty()}.joinToString("\n\n"))})
    }
    val controller = host.documents
    if(controller.packagePrompt==null) {
        if(controller.opening && request!=null)RequestProgressDialog(host,request.getInt("id"),"document-progress",controller.exportCancelled,
            enabled=!controller.exportCancelled,onCancel=controller::cancelExport)
        else if(controller.exporting)ProgressDialog(host,
            if(controller.publishing)host.catalog.getJSONObject("export_copy").getString("writing_image") else if(controller.exportCancelled)host.catalog.getJSONObject("document_delivery_copy").getString("cancelling") else host.catalog.getJSONObject("export_copy").getString("preparing"),
            "document-progress",enabled=!controller.publishing&&!controller.exportCancelled,onCancel=controller::cancelExport)
    }
    val packageCopy = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/vnd.capycanvas")) {uri -> controller.choosePackageCopy(uri)}
    val packagePreviewExport = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("image/png")) {uri -> controller.choosePackageCopy(uri,true)}
    controller.packagePrompt?.let {summary ->
        val close={if(!controller.packageCopying)controller.choosePackageCopy(null)}
        val copy={packageCopy.launch("Copy.capy")}
        val export={packagePreviewExport.launch("Preview.png")}
        val phone=host.snapshot?.getJSONObject("layout")?.objectOrNull("phone")!=null
        val responses=mutableListOf<DialogResponse>()
        if(!phone) {
            if(summary.getJSONObject("capabilities").optBoolean("export"))responses+=DialogResponse(summary.getString("export_preview"),"export-package-preview",enabled=!controller.packageCopying,action=export)
            responses+=DialogResponse(summary.getString("copy_original"),"copy-original-package",enabled=!controller.packageCopying,action=copy)
        }
        responses+=DialogResponse(summary.getString("close"),"package-close",enabled=!controller.packageCopying,action=close)
        DialogShell(host,summary.getJSONObject("dialog"),summary.getString("status"),onCancel=close,primaryEnabled=!controller.packageCopying,
            tag="preserved-package-preview",responses=responses,secondary=if(!phone)null else ({
                Column {
                    if(summary.getJSONObject("capabilities").optBoolean("export"))TextButton(export,enabled=!controller.packageCopying,modifier=Modifier.testTag("export-package-preview")){Text(summary.getString("export_preview"))}
                    TextButton(copy,enabled=!controller.packageCopying,modifier=Modifier.testTag("copy-original-package")){Text(summary.getString("copy_original"))}
                }
            }),body={padding -> Column(Modifier.padding(padding),verticalArrangement=Arrangement.spacedBy(12.dp)) {
                controller.packagePreview?.let{Image(it.asImageBitmap(),null,Modifier.fillMaxWidth().heightIn(max=320.dp))}
                summary.optString("body").takeIf{it.isNotEmpty()}?.let{Text(it)}
                if(controller.packageCopying)CircularProgressIndicator(Modifier.size(20.dp),strokeWidth=2.dp)
            }})
    }
    controller.profilePrompt?.let { SourceProfileDialog(host,it, controller::chooseProfile) }
    rememberDialogContent(controller.exportRequest)?.let {pending ->
        key(pending.getInt("id")) {ExportDialog(host,pending.getInt("id"),controller.exportRequest != null,{controller.cancel(pending.getInt("id"))},controller::chooseExport)}
    }
    val activity = LocalActivity.current
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        if (controller.images.choosing) {
            try {
                val uris = if (result.resultCode == Activity.RESULT_OK) result.data?.clipData?.imageUris(host.bootstrap!!.getString("action_failed")) ?: result.data?.data?.let(::listOf) else null
                controller.images.picked(uris, result.data?.flags ?: 0)
            } catch (e: Exception) { controller.images.cancel(); host.reportActionError(e.message ?: host.bootstrap!!.getString("action_failed")) }
        } else controller.picked(if (result.resultCode == Activity.RESULT_OK) result.data?.clipData?.let { clip -> (0 until clip.itemCount).map { clip.getItemAt(it).uri } } ?: result.data?.data?.let(::listOf) else null as List<Uri>?, result.data?.flags ?: 0)
    }
    LaunchedEffect(controller.images.choosing) {
        if (controller.images.choosing && !controller.images.pickerLaunched) {
            controller.images.pickerLaunched = true
            try { launcher.launch(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE); type = "*/*"
                putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                putExtra(Intent.EXTRA_MIME_TYPES, controller.images.mimeTypes)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
            }) } catch (e: Exception) { controller.images.cancel(); host.reportActionError(e.message ?: host.bootstrap!!.getString("action_failed")) }
        }
    }
    val view = LocalView.current
    LaunchedEffect(request?.getInt("id"), file.optLong("epoch")) { controller.observe(request, file, screenInfo(view)) }
    LaunchedEffect(state.objectOrNull("new_drawing") != null) { controller.newDrawingShown(state.objectOrNull("new_drawing") != null) }
    val link = state.array("requests").objects().firstOrNull { it.getJSONObject("kind").getString("type") == "open_link" }
    LaunchedEffect(link?.getInt("id")) {
        if (link != null) {
            val error = runCatching {
                val url = host.withNative { Native.query(it, obj("type" to "application_link", "link" to link.getJSONObject("kind").getString("link")).toString()) }
                activity?.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(org.json.JSONTokener(url).nextValue() as String)))
            }.exceptionOrNull()?.message
            host.dispatch(obj("type" to "complete_request", "id" to link.getInt("id"), "error" to error))
        }
    }
    val picker = controller.picker
    LaunchedEffect(picker) {
        if (picker != null && !picker.launched) {
            picker.launched = true
            val document = picker.request.getJSONObject("kind").getJSONObject("request")
            val lookup=document.getString("type")=="import_lookup"
            val opening = lookup || document.getString("type") in listOf("open", "place")
            val intent = Intent(if (opening) Intent.ACTION_OPEN_DOCUMENT else Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = if (opening) "*/*" else if (document.getString("type") == "export") controller.exportMime() else "application/vnd.capycanvas"
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
                if (opening && !lookup) putExtra(Intent.EXTRA_MIME_TYPES, controller.images.mimeTypes + arrayOf("application/vnd.capycanvas", "application/octet-stream"))
                if(lookup) putExtra(android.provider.DocumentsContract.EXTRA_INITIAL_URI,controller.lookupLocation ?: android.provider.DocumentsContract.buildRootUri("com.android.providers.downloads.documents","downloads"))
                if (document.getString("type") == "open") putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                if (!opening) putExtra(Intent.EXTRA_TITLE, document.getString("name"))
            }
            try { launcher.launch(intent) } catch (e: Exception) { controller.pickerFailed(e) }
        }
    }
    LaunchedEffect(file.optLong("epoch"), file.optBoolean("close_ready"), host.drawingTabs.switching, controller.working) { if (file.optBoolean("close_ready") && !host.drawingTabs.switching && !controller.working && !DocumentController.nativeFileJobsForTest) host.drawingTabs.acceptClose() }
    DrawingSelector(host)
    val adjacentRequest=state.array("requests").objects().firstOrNull { it.getJSONObject("kind").getString("type")=="adjacent_drawing" }
    LaunchedEffect(adjacentRequest?.getInt("id")) { if(adjacentRequest!=null) {
        host.dispatch(obj("type" to "complete_request","id" to adjacentRequest.getInt("id")))
        host.drawingTabs.adjacent(adjacentRequest.getJSONObject("kind").getBoolean("forward"))
    } }
    val selectRequest = state.array("requests").objects().firstOrNull { it.getJSONObject("kind").getString("type") == "select_drawing" }
    LaunchedEffect(selectRequest?.getInt("id")) { if (selectRequest != null) {
        host.dispatch(obj("type" to "complete_request", "id" to selectRequest.getInt("id")))
        val kind = selectRequest.getJSONObject("kind")
        host.drawingTabs.select(kind.getLong("id"), kind.getBoolean("close"))
    } }
    val drawingsRequest=state.array("requests").objects().firstOrNull { it.getJSONObject("kind").getString("type")=="drawings" }
    LaunchedEffect(drawingsRequest?.getInt("id")) { if(drawingsRequest!=null) { host.drawingTabs.selector=true; host.dispatch(obj("type" to "complete_request","id" to drawingsRequest.getInt("id"))) } }
    // Registered before workspace/popup handlers, which get first refusal.
    BackHandler(host.snapshot?.getJSONObject("layout")?.objectOrNull("phone") == null) { host.drawingTabs.closeSelected() }
    ImportAndTransformControls(host)
    ClipboardProgress(host.documents.clipboard)
    host.hostError?.let { message ->
        DialogShell(host,host.bootstrap!!.getJSONObject("file_error_dialog"),host.bootstrap!!.getString("cannot_open_file"),onCancel=host::dismissHostError,tag="file-error",
            responses=listOf(DialogResponse(common.getString("ok"),"file-error-ok",action=host::dismissHostError)),body={Text(message)})
    }
    if (request != null && !controller.working) {
        val id = request.getInt("id")
        val document = request.getJSONObject("kind").getJSONObject("request")
        when (document.getString("type")) {
            "repair_source_profile", "rasterize_source" -> if (!DocumentController.nativeFileJobsForTest) key(id) { SourceEditDialog(host, request) }
            "properties" -> key(id) { DocumentPropertiesDialog(host, { controller.cancel(id) }, { controller.appearance(id) }) }
            "change_color", "color_history" -> if (!DocumentController.nativeFileJobsForTest) key(id) { DocumentColorDialog(host, request) }
            "confirm_close" -> DialogShell(host,options.getJSONObject("dialog"),document.getString("title"),onCancel = { controller.close(id,"cancel") },tag = "document-close",
                responses = listOf(
                    DialogResponse(common.getString("cancel"),"document-close-cancel") { controller.close(id,"cancel") },
                    DialogResponse(options.getString("discard_label"),"document-close-discard") { controller.close(id,"discard") },
                    DialogResponse(common.getString("save"),"document-close-save",accent = true) { controller.close(id,"save") }),
                body = { padding -> Text(options.getString("unsaved_description"),Modifier.padding(padding)) })
        }
    }
}

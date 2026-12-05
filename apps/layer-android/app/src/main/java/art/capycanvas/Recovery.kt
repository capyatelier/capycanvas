package art.capycanvas

import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.File
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

internal class RecoveryChoice(val key: String, val cause: String)

internal class RecoveryController(private val host: CanvasHost) {
    private val directory get() = File(host.storage.sessions, "packed")
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val storage = Mutex()
    private class Owner(val key: String)
    private val owners = mutableMapOf<Long, Owner>()
    private var held: SessionOwners.Held? = null
    private var stores = 0L
    var handle = 0L; private set
    private var order = emptyList<String>()
    private class PublicationFailure(val published: Boolean, message: String): IllegalStateException(message)
    private var polling: Job? = null
    private var checkpoint: Job? = null
    private var restoring: Job? = null
    private var started = false
    private var closed = false
    private var backgrounded = false
    private val open = java.util.concurrent.atomic.AtomicLong()
    var choice by mutableStateOf<RecoveryChoice?>(null); private set
    var working by mutableStateOf(false); private set
    var ready by mutableStateOf(false); private set
    private suspend fun reportFailure(error: Exception, recovery: Boolean = false) {
        if(!closed)host.reportActionError(host.withNative {Native.sessionFailure(it,error.message.orEmpty(),recovery)})
    }
    private fun claim(path: File) = SessionOwners.claim(path)
    private fun published(result: String) {
        val publication = JSONObject(result)
        if(!publication.isNull("error"))throw PublicationFailure(publication.getBoolean("published"),publication.getString("error"))
    }
    private suspend fun publish(update: () -> String) = published(withContext(Dispatchers.IO) {update()})
    suspend fun storeCoordinator():Long = withContext(NonCancellable+Dispatchers.Main.immediate) {
        if(stores == 0L)stores = Native.sessionStoresOpen(checkNotNull(held).path.absolutePath)
        host.withNative {Native.sessionWatchPressure(it,stores)}
        stores
    }
    private suspend fun bind(id:Long):String = Native.sessionBind(storeCoordinator(),id)
    fun start() {
        if (started || closed) return
        started = true
        restoring = scope.launch {
            try {
                val (placeholder, stamp) = host.withNative {h ->
                    val id = JSONObject(Native.documentTabs(h,obj("op" to "view").toString())).getLong("selected")
                    id to Native.sessionStamp(h,id)
                }
                val setAside = mutableListOf<String>()
                handle = withContext(NonCancellable+Dispatchers.IO) {
                    Native.sessionImport(host.storage.sessions.absolutePath)
                    var selected: SessionOwners.Held? = null
                    for(path in directory.listFiles().orEmpty().filter {it.isDirectory&&File(it,"session.json").isFile}
                        .sortedByDescending {File(it,"session.json").lastModified()}) {
                        val owner = claim(path) ?: continue
                        val claimed = try {JSONObject(Native.sessionManifestClaim(File(path,"session.json").absolutePath))}
                            catch(e: Exception) {setAside.add(e.message.orEmpty());owner.close();continue}
                        if(claimed.has("set_aside")) {setAside.add(claimed.getString("set_aside"));owner.close();continue}
                        val saved = claimed.optJSONObject("manifest")
                        val keys = saved?.array("drawings")?.objects()?.map {it.getString("key")}.orEmpty()
                        if(saved != null&&keys.isEmpty())try {Native.sessionCollect(path.absolutePath,"[]")}finally {owner.close()}
                        else if(selected == null) {selected = owner;order = keys} else owner.close()
                    }
                    fun recover(source: SessionOwners.Held) = Native.sessionRecoveryClaim(File(source.path,"session.json").absolutePath,placeholder,stamp).also {held = source}
                    selected?.let {source -> try {recover(source)} catch(e: Exception) {setAside.add(e.message.orEmpty());source.close();order = emptyList();null}}
                        ?: recover(checkNotNull(claim(File(directory,UUID.randomUUID().toString()))))
                }
                host.withNative {Native.sessionRecoveryLive(it,handle)}
                for(detail in setAside)reportFailure(IllegalStateException(detail),true)
                try {publish {Native.sessionRecoveryStage(handle,"[]",0)}} catch(e: PublicationFailure) {reportFailure(e)}
                capture()
                if(!closed)polling = scope.launch {while (!closed) { delay(Native.sessionCheckpointInterval()); capture(false)?.join() }}
                restore()
                arrange()
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { reportFailure(e) }
            finally { ready = true }
        }
    }
    private suspend fun restore() = try {
        while(!closed) {
            val step = JSONObject(Native.sessionRecoveryNext(handle,JSONArray(owners.values.map {it.key}).toString()))
            if(step.getString("type") != "attempt") {
                choice = step.array("choices").objects().firstOrNull()?.let {RecoveryChoice(it.getString("key"),if(it.isNull("cause")) "" else it.getString("cause"))}
                break
            }
            attempt(step.getString("key"))
        }
    } catch(e: CancellationException) {throw e}
    catch(e: Exception) {reportFailure(e,true)}
    private suspend fun end(ticket: Long, live: Long, cause: String?) {
        if(ticket == 0L||!open.compareAndSet(ticket,0L))return
        try {published(withContext(NonCancellable+Dispatchers.IO) {Native.sessionRecoveryEnd(handle,ticket,live,cause)})}
        catch(e: Exception) {reportFailure(e,true)}
    }
    private suspend fun attempt(key: String) {
        val ticket = withContext(NonCancellable+Dispatchers.IO) {Native.sessionRecoveryBegin(handle,key).also(open::set)}
        if(ticket == 0L)return
        var task = 0L
        var adopted: JSONObject? = null
        var cause: String? = ""
        try {
            task = withContext(NonCancellable) {host.withNative {Native.sessionRestoreTask(it)}}
            val backing = storeCoordinator()
            withContext(Dispatchers.IO) {
                val location = Native.sessionRead(task,backing,handle,key)
                val observed = host.documents.observeDestination(location.takeUnless {it == "null"}?.let {JSONObject(it).getString("uri")},task)
                Native.sessionPrepare(task,observed)
            }
            adopted = JSONObject(withContext(NonCancellable) {host.withNative {Native.sessionAdopt(it,task,handle,ticket)}})
            owners[adopted.getLong("id")] = Owner(key)
            cause = null
        } catch(e: Exception) {
            cause = e.message.orEmpty()
            if(e is CancellationException)throw e
        } finally {
            withContext(NonCancellable) {
                try {end(ticket,adopted?.getLong("id") ?: 0L,cause)}
                finally {withContext(Dispatchers.IO) {Native.sessionFree(task)}}
            }
        }
        adopted?.let {host.drawingTabs.restored(it.getBoolean("replaced"))}
    }
    private suspend fun arrange() {
        val ids = order.mapNotNull {key -> owners.entries.firstOrNull {it.value.key == key}?.key}
        if(ids.isNotEmpty())host.drawingTabs.query(obj("op" to "restore_order","ids" to JSONArray(ids)))
    }
    private suspend fun save(cleanExit: Boolean,force:Boolean = true): Boolean = storage.withLock {
        val view = JSONObject(host.withNative {Native.sessionRecoveryLive(it,handle)})
        val live = view.array("tabs").values().map {(it as Number).toLong()}.map {id -> id to bind(id)}
        live.forEach {(id,key) -> owners.getOrPut(id) {Owner(key)}}
        val drawings = JSONArray(live.map {(id,key) -> obj("id" to id,"key" to key)}).toString()
        publish {Native.sessionRecoveryStage(handle,drawings,view.getLong("selected"))}
        for ((id,_) in live) {
            val stamp = host.withNative { Native.sessionStamp(it, id) }
            if(!Native.sessionCheckpointNeeded(storeCoordinator(),id,stamp,force))continue
            val task = host.withNative { Native.sessionCapture(it, id) }
            if(task == 0L)return@withLock false
            try { val backing = storeCoordinator(); withContext(Dispatchers.IO) { Native.sessionCommit(task, backing,id) } }
            finally { withContext(NonCancellable + Dispatchers.IO) { Native.sessionFree(task) } }
        }
        publish {Native.sessionRecoveryCheckpoint(handle,drawings,view.getLong("selected"),cleanExit)}
        true
    }
    fun capture(force:Boolean = true): Job? {
        checkpoint?.takeIf { it.isActive }?.let { return it }
        if (!started || closed || backgrounded || handle == 0L || host.drawingTabs.switching) return null
        return scope.launch {
            try { save(false,force) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) {reportFailure(e)}
        }.also { checkpoint = it }
    }
    fun foreground() {backgrounded=false;capture()}
    fun background() {
        backgrounded=true
        if(!closed&&!host.drawingTabs.closingWindow)scope.launch {if(flush()&&!backgrounded)capture()}
    }
    suspend fun flush(): Boolean = protect(true)
    suspend fun checkpointForSave(): Boolean = protect(false)
    private suspend fun protect(cleanExit: Boolean): Boolean {
        if (!started || closed) return false
        return try {
            while (handle == 0L&&!ready&&!closed) delay(20)
            if(closed||handle == 0L)return false
            checkpoint?.join()
            withTimeout(30_000) { while(!save(cleanExit)) { host.documentChanged(); delay(16) } }
            true
        } catch (e: CancellationException) { throw e }
        catch (e: Exception) {reportFailure(e);false}
    }
    suspend fun remove(id: Long): Unit = storage.withLock {
        val key = owners[id]?.key ?: return@withLock
        withContext(Dispatchers.IO) {Native.sessionStorePrepareRetirement(storeCoordinator(),id)}
        try {publish {Native.sessionRecoveryClose(handle,key)}}
        catch(e:PublicationFailure) {
            if(!e.published)throw e
            reportFailure(e)
        }
        Unit
    }
    suspend fun closed(id: Long): Unit = storage.withLock {
        if(owners.remove(id)!=null)try {withContext(Dispatchers.IO) {Native.sessionStoreRetire(storeCoordinator(),id)}}
        catch(e:Exception) {reportFailure(e)}
        Unit
    }
    fun choose(key: String, decision: String) {
        if(working||closed||restoring?.isActive == true)return
        working = true
        restoring = scope.launch {
            try {
                if(decision == "discard")storage.withLock {
                    val backing = storeCoordinator()
                    withContext(Dispatchers.IO) {Native.sessionPrepareRetirement(backing,key)}
                    publish {Native.sessionRecoveryChoose(handle,key,decision)}
                    withContext(Dispatchers.IO) {Native.sessionRetireCopy(backing,key)}
                } else publish {Native.sessionRecoveryChoose(handle,key,decision)}
                restore()
            } catch(e:CancellationException) {throw e}
            catch(e:Exception) {reportFailure(e,true)}
            finally {working = false}
        }
    }
    fun close(after: () -> Unit) {
        closed = true; polling?.cancel(); restoring?.cancel()
        val accepted = scope.coroutineContext.job.children.toList()
        scope.launch {
            try {
                end(open.get(),0L,host.bootstrap?.optString("editor_closed").orEmpty())
                if(handle != 0L)withTimeout(30_000) {while(!save(true)) {host.withNative {Native.sessionSettle(it,System.nanoTime())};delay(16)}}
            } catch(e:Exception) {reportFailure(e)}
            finally {
                try {after()} finally {
                    try {withContext(NonCancellable) {
                        accepted.joinAll()
                        storage.withLock {withContext(Dispatchers.IO) {
                            try {if(stores != 0L)Native.sessionStoresFree(stores)}
                            finally {try {held?.close()}finally {if(handle != 0L)Native.sessionRecoveryFree(handle)}}
                        }}
                    }} finally {scope.cancel()}
                }
            }
        }
    }
}

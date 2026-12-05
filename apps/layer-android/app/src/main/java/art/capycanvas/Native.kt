package art.capycanvas

import android.view.Surface

/** Only CanvasHost's render Looper can access a native session handle. */
internal object Native {
    @JvmStatic external fun launchMarkSize(width: Float, height: Float): Float
    @JvmStatic external fun workspaceNameError(name: String, language: String): String
    @JvmStatic external fun profileMatches(entries: String, query: String, language: String): String
    @JvmStatic external fun nativeCaption(request: String, language: String = ""): String
    @JvmStatic external fun drawerFrame(request: String): String
    @JvmStatic external fun shaderInput(handle: Long)
    init { System.loadLibrary("layer_android") }
    @JvmStatic external fun servePhoto(input: Int, output: Int, errors: Int, sourceBytes: Long, codecBytes: Long, dimension: Int): Boolean
    @JvmStatic external fun bootstrap(saved: String, locales: Array<String>): String
    @JvmStatic external fun storage(config: String, data: String, state: String, cache: String, temp: String): String
    @JvmStatic external fun languageRequest(handle: Long, locales: Array<String>): String?
    @JvmStatic external fun prepareLanguage(language: String): Long
    @JvmStatic external fun publishLanguage(handle: Long, generation: Long, context: Long, busy: Boolean)
    @JvmStatic external fun freeLanguage(context: Long)
    @JvmStatic external fun create(saved: String, locales: Array<String>, screen: String, profiling: Boolean): Long
    @JvmStatic external fun setWake(handle: Long, owner: CanvasHost?)
    @JvmStatic external fun destroy(handle: Long)
    @JvmStatic external fun attach(handle: Long, surface: Surface)
    @JvmStatic external fun displayStatus(handle: Long): String
    @JvmStatic external fun renderingPending(handle: Long): Boolean
    @JvmStatic external fun rendererMemory(handle: Long): String
    @JvmStatic external fun displayInfo(handle: Long, available: Boolean)
    @JvmStatic external fun displayRefresh(handle: Long, hertz: Float)
    @JvmStatic external fun screenInfo(handle: Long, name: String, wide: Boolean, panelWide: Boolean, hdr: Boolean, peak: Float)
    @JvmStatic external fun finishStartupCatalog(handle: Long)
    @JvmStatic external fun resetGpu(handle: Long)
    external fun surfacePixelsForTest(handle: Long): ByteArray
    external fun destroyGpuForTest(handle: Long)
    @JvmStatic external fun detach(handle: Long)
    @JvmStatic external fun resize(handle: Long, width: Int, height: Int, density: Float)
    @JvmStatic external fun scroll(handle: Long, x: Float, y: Float, dx: Float, dy: Float, zoom: Boolean, horizontal: Boolean)
    @JvmStatic external fun dispatch(handle: Long, action: String)
    @JvmStatic external fun imageObjects(handle: Long): String
    @JvmStatic external fun beginObjectMotion(handle: Long, objectIds: String)
    @JvmStatic external fun previewObjectMotion(handle: Long, delta: String): Long
    @JvmStatic external fun finishObjectMotion(handle: Long, commit: Boolean): Long
    @JvmStatic external fun input(handle: Long, input: String): String
    @JvmStatic external fun predictionAvailability(handle: Long, available: Boolean)
    @JvmStatic external fun touchPolicy(handle: Long, tapMs: Int, slop: Float, verticalDpi: Float = 0f)
    @JvmStatic external fun pointer(handle: Long, id: Long, tool: Int, button: Int, records: DoubleArray, count: Int, predicted: Boolean, deviceFlags: Int)
    @JvmStatic external fun canvasBarHold(handle: Long): Int
    /** Milliseconds until the next frame: 0 now, -1 none. */
    @JvmStatic external fun frame(handle: Long, now: Long, presentation: Long): Long
    /** First buffer on the current surface has completed GPU work. */
    @JvmStatic external fun surfaceReady(handle: Long): Boolean
    @JvmStatic external fun frameCost(handle: Long, output: LongArray)
    @JvmStatic external fun snapshot(handle: Long): String?
    @JvmStatic external fun modelUpdate(handle: Long): String?
    @JvmStatic external fun panelVectors(handle: Long): IntArray
    @JvmStatic external fun strokeRecordingData(handle: Long): ByteArray
    @JvmStatic external fun paperPreview(handle: Long, id: String): ByteArray?
    @JvmStatic external fun brushPadStamp(handle: Long, knownRequest: Long): Array<Any>?
    @JvmStatic external fun brushSwatch(handle: Long, id: Int, knownRequest: Long): Array<Any>?
    @JvmStatic external fun tipPreview(handle: Long, id: String): ByteArray?
    @JvmStatic external fun texturePreview(handle: Long, id: String): ByteArray?
    @JvmStatic external fun brushMenu(handle: Long, id: Int): String
    @JvmStatic external fun checkBrushName(handle: Long, id: Int, name: String): String?
    @JvmStatic external fun query(handle: Long, query: String): String
    /** Stateless shared color forms/previews; safe without a session handle. */
    @JvmStatic external fun colorUi(request: String, language: String = ""): String
    @JvmStatic external fun workspace(handle: Long, request: String): String
    @JvmStatic external fun navigatorPlacements(handle: Long, placements: String)
    @JvmStatic external fun glassRegions(handle: Long, glass: String, triangles: FloatArray)
    @JvmStatic external fun takeFilterPreviews(handle: Long): Array<Any>?
    @JvmStatic external fun toolbarStamp(handle: Long, context: String, knownRequest: Long): Array<Any>?
    @JvmStatic external fun takeScopes(handle: Long): Array<Any>?
    @JvmStatic external fun documentTabs(handle: Long, request: String): String
    @JvmStatic external fun documentSwitch(handle: Long, id: Long, close: Boolean): Long
    @JvmStatic external fun documentResumeWork(task: Long)
    @JvmStatic external fun documentResume(handle: Long, task: Long)
    @JvmStatic external fun documentResumeFree(task: Long)
    @JvmStatic external fun documentStorageWait(handle:Long):Long
    @JvmStatic external fun documentStorageWaitWork(task:Long)
    @JvmStatic external fun documentStorageWaitFree(task:Long)
    @JvmStatic external fun projectParkReady(handle: Long, task: Long): Boolean
    /** File worker only: atomic publication of a captured recovery snapshot. */
    @JvmStatic external fun projectTask(handle: Long, request: Int, location: String, epoch: Long, revision: Long): Long
    @JvmStatic external fun importSource(prefix: ByteArray): String
    @JvmStatic external fun photoFormats(): String
    @JvmStatic external fun imageImportContext(handle: Long, screen: String, destination: String): String
    @JvmStatic external fun imageImportTask(handle: Long, request: Int, context: String, cancel: Long, nonce: String = ""): Long
    @JvmStatic external fun imageImportRead(task: Long, fd: Int, name: String)
    @JvmStatic external fun imageImportProfilePrompt(task: Long): String
    @JvmStatic external fun imageImportAssumeProfile(task: Long, profile: String)
    @JvmStatic external fun imageImportPrepare(task: Long)
    @JvmStatic external fun imageImportParkReady(handle: Long, task: Long): Boolean
    @JvmStatic external fun imageImportAdopt(handle: Long, task: Long)
    @JvmStatic external fun imageImportFree(task: Long)
    @JvmStatic external fun clipTask(handle: Long, request: Int): Long
    @JvmStatic external fun clipTaskLarge(task: Long): Boolean
    @JvmStatic external fun documentRequestTitle(handle: Long, id: Int): String?
    @JvmStatic external fun clipRun(task: Long, control: Long, nonce: String): Long
    @JvmStatic external fun clipTaskFree(task: Long)
    @JvmStatic external fun clipWritePng(clip: Long, path: String)
    @JvmStatic external fun clipAdopt(handle: Long, request: Int, clip: Long, control: Long = 0)
    @JvmStatic external fun clipFree(clip: Long)
    @JvmStatic external fun clipNonce(handle: Long): String?
    @JvmStatic external fun replaceExportPresets(current: ByteArray, expected: ByteArray, next: ByteArray): ByteArray
    /** File worker only; consumes the detached descriptor, retains the task. */
    @JvmStatic external fun exportPresets(bytes: ByteArray, request: String, color: String): Array<Any?>
    @JvmStatic external fun sessionStamp(handle: Long, id: Long): String
    @JvmStatic external fun sessionCapture(handle: Long, id: Long): Long
    @JvmStatic external fun sessionSettle(handle: Long, now: Long)
    @JvmStatic external fun sessionStoresOpen(directory: String): Long
    @JvmStatic external fun sessionWatchPressure(handle:Long,stores:Long)
    @JvmStatic external fun sessionCheckpointInterval():Long
    @JvmStatic external fun sessionCheckpointNeeded(stores:Long,id:Long,stamp:String,force:Boolean):Boolean
    @JvmStatic external fun sessionBind(stores:Long,id:Long,key:String? = null):String
    @JvmStatic external fun sessionImport(directory: String): String
    @JvmStatic external fun sessionStoresFree(store: Long)
    @JvmStatic external fun sessionStoreRetire(store: Long,id:Long)
    @JvmStatic external fun sessionStorePrepareRetirement(store: Long,id:Long)
    @JvmStatic external fun sessionPrepareRetirement(stores:Long,key:String)
    @JvmStatic external fun sessionRetireCopy(stores:Long,key:String)
    @JvmStatic external fun sessionCommit(task: Long, store: Long,id:Long)
    @JvmStatic external fun sessionRecoveryClaim(path: String, placeholder: Long, stamp: String): Long
    @JvmStatic external fun sessionRecoveryFree(recovery: Long)
    @JvmStatic external fun sessionRecoveryNext(recovery: Long, live: String): String
    @JvmStatic external fun sessionRecoveryBegin(recovery: Long, key: String): Long
    @JvmStatic external fun sessionRecoveryEnd(recovery: Long, ticket: Long, live: Long, cause: String?): String
    @JvmStatic external fun sessionRecoveryChoose(recovery: Long, key: String, choice: String): String
    @JvmStatic external fun sessionRecoveryStage(recovery: Long, live: String, active: Long): String
    @JvmStatic external fun sessionRecoveryCheckpoint(recovery: Long, live: String, active: Long, cleanExit: Boolean): String
    @JvmStatic external fun sessionRecoveryClose(recovery: Long, key: String): String
    @JvmStatic external fun sessionRecoveryLive(handle: Long, recovery: Long): String
    @JvmStatic external fun sessionRestoreTask(handle: Long): Long
    @JvmStatic external fun sessionFailure(handle: Long, detail: String, recovery: Boolean): String
    @JvmStatic external fun sessionRead(task: Long, store: Long, recovery: Long, key: String): String
    @JvmStatic external fun sessionObserve(task: Long, fd: Int): String
    @JvmStatic external fun sessionPrepare(task: Long, observed: String)
    @JvmStatic external fun sessionAdopt(handle: Long, task: Long, recovery: Long, ticket: Long): String
    @JvmStatic external fun documentPrepareClose(handle: Long): Long
    @JvmStatic external fun documentCommitClose(handle: Long, job: Long): Long
    @JvmStatic external fun documentReleasePreparedClose(handle: Long, job: Long)
    @JvmStatic external fun sessionFree(task: Long)
    @JvmStatic external fun sessionManifestClaim(path: String): String
    @JvmStatic external fun sessionCollect(directory: String, keys: String)
    @JvmStatic external fun sessionClose(handle: Long)
    @JvmStatic external fun sessionFingerprint(fd: Int): String
    @JvmStatic external fun sessionDestination(handle: Long): String
    @JvmStatic external fun sessionDestinationMatches(expectation: String, observed: String): Boolean
    @JvmStatic external fun sessionRecordDestination(handle: Long, location: String, fingerprint: String)
    @JvmStatic external fun sessionCompleteSave(handle: Long, request: Int, location: String, fingerprint: String)
    @JvmStatic external fun profileLibrary(request: String, bytes: ByteArray): String
    @JvmStatic external fun paletteFile(request: String, bytes: ByteArray): Array<Any>
    @JvmStatic external fun projectPackagePrompt(task: Long): String
    @JvmStatic external fun projectPackagePreview(task: Long): IntArray
    @JvmStatic external fun projectPackageWrite(task: Long, fd: Int, preview: Boolean)
    @JvmStatic external fun projectProfilePrompt(task: Long): String
    @JvmStatic external fun projectAssumeProfile(task: Long, profile: String)
    @JvmStatic external fun projectOpenControl(task: Long, control: Long)
    @JvmStatic external fun projectWork(task: Long, fd: Int, papers: String)
    @JvmStatic external fun projectAdopt(handle: Long, task: Long, location: String)
    @JvmStatic external fun projectFree(task: Long)
    @JvmStatic external fun documentComplete(handle: Long, request: Int, success: Boolean, error: String)
    @JvmStatic external fun documentClose(handle: Long, request: Int, decision: String)
    @JvmStatic external fun documentInfoTask(handle: Long): Long
    @JvmStatic external fun documentInfo(task: Long): String
    @JvmStatic external fun sourceTask(handle: Long, id: Int, cancel: Long): Long
    @JvmStatic external fun sourceWork(task: Long, profile: String)
    @JvmStatic external fun sourcePrepareComparison(handle: Long, task: Long)
    @JvmStatic external fun sourceCompare(task: Long): String
    @JvmStatic external fun sourcePreview(task: Long, after: Boolean): ByteArray
    @JvmStatic external fun sourceAdopt(handle: Long, task: Long)
    @JvmStatic external fun sourceFree(task: Long)
    @JvmStatic external fun colorTask(handle: Long, id: Int, cancel: Long): Long
    @JvmStatic external fun colorWork(task: Long, choice: String, copy: Boolean = false): String
    @JvmStatic external fun colorPreview(task: Long, after: Boolean): ByteArray
    @JvmStatic external fun colorAdopt(handle: Long, task: Long)
    @JvmStatic external fun colorCopyTask(handle: Long, source: Long): Long
    @JvmStatic external fun colorCopyPrepare(copy: Long, source: Long)
    @JvmStatic external fun colorCopyReady(handle: Long, copy: Long, source: Long): Boolean
    @JvmStatic external fun colorCopyAdopt(handle: Long, copy: Long, source: Long)
    @JvmStatic external fun colorCopyFree(copy: Long)
    @JvmStatic external fun colorFree(task: Long)
    @JvmStatic external fun paperTask(handle: Long, request: Int, directory: String): Long
    @JvmStatic external fun tipListTask(handle: Long, directory: String): Long
    @JvmStatic external fun paperImports(task: Long): Boolean
    @JvmStatic external fun paperWork(task: Long, fd: Int, name: String)
    @JvmStatic external fun paperApply(handle: Long, task: Long)
    @JvmStatic external fun paperCancel(task: Long)
    @JvmStatic external fun paperFree(task: Long)
    @JvmStatic external fun paperImportTask(handle: Long, directory: String): Long
    @JvmStatic external fun captureControl(): Long
    @JvmStatic external fun proofTexture(edge: Int): IntArray
    @JvmStatic external fun proofControl(handle: Long, action: String)
    @JvmStatic external fun toneStatus(handle: Long): String
    @JvmStatic external fun presentationTimings(handle: Long, enabled: Boolean): String
    @JvmStatic external fun completionTimings(handle: Long, enabled: Boolean): String
    @JvmStatic external fun proofTask(handle: Long, id: Int, recipe: String, control: Long): Long
    @JvmStatic external fun proofWork(task: Long)
    @JvmStatic external fun proofCheck(handle: Long, task: Long)
    @JvmStatic external fun proofPreservation(task: Long): ByteArray?
    @JvmStatic external fun proofApply(handle: Long, task: Long, preserved: Boolean)
    @JvmStatic external fun proofFailed(handle: Long, task: Long, error: String)
    @JvmStatic external fun proofFailedReason(handle: Long, task: Long, reason: String)
    @JvmStatic external fun proofRelease(task: Long)
    @JvmStatic external fun captureCancel(control: Long)
    @JvmStatic external fun captureFree(control: Long)
    @JvmStatic external fun inspectionTask(handle: Long, control: Long): Long
    @JvmStatic external fun inspectionSample(task: Long, source: String, x: Float, y: Float, width: Int): String
    @JvmStatic external fun inspectionStatistics(task: Long, source: String, preview: Boolean, selection: Boolean, waveform: Boolean = false): String
    @JvmStatic external fun inspectionLevelsStatistics(task: Long, source: String): String
    @JvmStatic external fun inspectionOutput(task: Long, recipe: String): Array<Any>
    @JvmStatic external fun projectExportOptions(task: Long, recipe: String)
    @JvmStatic external fun projectExportTask(handle: Long, request: Int, now: Long, cancel: Long = 0): Long
    /** Pure shared number-field math; no native session handle or GPU work. */
    @JvmStatic external fun number(request: String, language: String = ""): String
    @JvmStatic external fun numericLabels(label: String, language: String = ""): String
    @JvmStatic external fun toolbarUi(request: String, language: String = ""): String
    @JvmStatic external fun phoneUi(request: String): String
    @JvmStatic external fun dialogUi(request: String): String
    @JvmStatic external fun deviceClass(handle: Long, phone: Boolean)
    @JvmStatic external fun launchInteraction(handle: Long, open: Boolean)
    /** Pure shared color-wheel hit geometry, independent of the render thread. */
    @JvmStatic external fun bubbleUi(request: String): String
    @JvmStatic external fun colorWheelHit(request: String): String
    @JvmStatic external fun colorHueStops(shape: String, space: String): String
    /** Shared sRGB field raster as Android ARGB pixels; no session access. */
    @JvmStatic external fun colorFieldMapped(size: Int, state: String, rendition: String): IntArray
    @JvmStatic external fun colorFieldPixels(size: Int, hue: Float, shape: String, space: String): IntArray
}

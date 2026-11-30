import SwiftUI
import Darwin
#if os(iOS)
import UIKit
#endif

@MainActor final class CameraReadout: ObservableObject {
    private(set) var value = JSON()
    private(set) var text = ""
    private(set) var settled = ""
    var observers = 0
    var show: ((String) -> Void)?
    private var settle: DispatchWorkItem?
    func receive(_ camera: JSON) {
        guard !SnapshotProjection.equal(value.raw, camera.raw) else { return }
        let next = "\(Int((camera["zoom"].number * 100).rounded()))% · \(Int((camera["rotation"].number * 180 / .pi).rounded()))°"
        let resized = next.count != text.count
        if observers > 0 || resized { objectWillChange.send() }
        value = camera
        guard next != text else { return }
        text = next
        if resized { settled = next }
        show?(next)
        settle?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.settled != self.text else { return }
            self.objectWillChange.send()
            self.settled = self.text
        }
        settle = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: work)
    }
}

@MainActor final class EditorStore: ObservableObject {
    private let ui = EditorSnapshotState()
    private(set) var colorPreferences = ColorPreferencesStore(locations: nil)
    let camera = CameraReadout()
    @Published var displayDetails = DisplayDetails()
    @Published var displayHeadroom: Double = 1
    @Published var keyboardInset: CGFloat = 0
    @Published var navigationInset: CGFloat = 0
    var obscuredBottom: CGFloat { max(keyboardInset, navigationInset) }
    var phoneVisibleArea: CGRect? {
        let layout = snapshot["layout"], insets = state["phone"]["insets"], viewport = layout["viewport"]
        guard !layout["phone"].isNull else { return nil }
        return CGRect(x: insets[0].number, y: insets[1].number,
            width: max(0, viewport[0].number - insets[0].number - insets[2].number),
            height: max(0, viewport[1].number - insets[1].number - insets[3].number))
            .intersection(CGRect(x: 0, y: 0, width: viewport[0].number, height: max(0, viewport[1].number - Double(obscuredBottom))))
    }
    @Published var catalog = JSON()
    @Published private(set) var bootstrap = JSON()
    @Published private(set) var interfaceLanguage = ""
    @Published private(set) var languageGeneration: UInt64 = 0
    var bootstrapChanged: (() -> Void)?
    @Published var failure: String?
    private var lastCanvasDiagnostic: String?
    private static let diagnosticEnvironment: String = {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "unknown"
        let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "unknown"
        #if os(macOS)
        var size = 0
        sysctlbyname("hw.model", nil, &size, nil, 0)
        var model = [UInt8](repeating: 0, count: max(1, size))
        let machine = sysctlbyname("hw.model", &model, &size, nil, 0) == 0
            ? String(decoding: model.prefix { $0 != 0 }, as: UTF8.self) : "unknown"
        #else
        var system = utsname()
        uname(&system)
        let machine = withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
        #endif
        return "Capy Canvas \(version) (\(build))\n\(ProcessInfo.processInfo.operatingSystemVersionString)\n\(machine)"
    }()
    var canvasDiagnostic: String {
        let renderer = snapshot["error"].string
        return Self.diagnostic(renderer.isEmpty ? failure ?? "" : renderer)
    }
    private static func diagnostic(_ error: String) -> String { "\(error)\n\n\(diagnosticEnvironment)" }
    @Published var canvasSubmitted = false
    var canvasReady: Bool { canvasSubmitted && snapshot["canvas_ready"].bool }
    var launchVisible: Bool { failure == nil && (snapshot["launch"].isNull || snapshot["launch"]["visible"].bool) }
    var launchRevealCut: Bool { snapshot["launch"]["finished"].bool && !snapshot["launch"]["revealing"].bool }
    @Published private(set) var restartingCanvas = false
    @Published var storageFailure: String?
    @Published var storagePending = true
    @Published var canRetryStorage = false
    private var hostSurfaces = Set<UUID>()
    func hostSurface(_ id: UUID, shown: Bool) {
        let wasOpen = !hostSurfaces.isEmpty
        if shown { hostSurfaces.insert(id) } else { hostSurfaces.remove(id) }
        if wasOpen != !hostSurfaces.isEmpty { native?.launchInteraction(!hostSurfaces.isEmpty) }
    }
    private static let instances = NSHashTable<EditorStore>.weakObjects()
    func paperLibraryChanged() {
        guard let paperDirectory else { return }
        for store in Self.instances.allObjects where store.paperDirectory == paperDirectory { store.papers.reload() }
    }
    var acceptsGamepad: (() -> Bool)?
    static var gamepadTarget: EditorStore? { instances.allObjects.first { $0.acceptsGamepad?() == true } }
    #if os(macOS)
    var otherWindows: Int {
        Self.instances.allObjects.filter { $0 !== self && $0.projectFiles.presentationWindow?.isVisible == true }.count
    }
    #endif
    /// Measured native window controls; editor geometry otherwise comes from Rust.
    @Published var headerLeadingInset: CGFloat?
    var cameraRevision: UInt64 = 0
    var wake: (() -> Void)?
    var observeDisplayHeadroom: (() -> Void)?
    var interruptInput: (() -> Void)?
    var focusWindow: (() -> Void)?
    var focusCanvas: (() -> Void)?
    var cursorChanged: (() -> Void)?
    var navigationCursor: String { snapshot["color_preview"]["fill_gesture"]["resize_cursor"].bool ? "ew-resize" : snapshot["navigation_cursor"].string }
    var measuredPenResponse: String?
    var penResponseBounds: CGRect? {
        guard let measuredPenResponse else { return nil }
        let view = state[measuredPenResponse + "_calibration"]
        guard !view.isNull else { return nil }
        let bounds = view["bounds"]
        return CGRect(x: bounds["x"].number, y: bounds["y"].number, width: bounds["width"].number, height: bounds["height"].number)
    }
    var systemSceneID: String?
    let sessionIdentity: String
    private var launch: ((JSON?) -> Void)?
    var phoneMetricsChanged: (() -> Void)?
    private var phoneMetricsContext: String?
    private(set) var native: NativeOwner?
    private(set) var workspaces: WorkspaceController?
    private var drawingWorkload: AnyObject?
    lazy var layerThumbnails = LayerThumbnails(store: self)
    let layerSwipe = LayerSwipe()
    lazy var filterPreviews = FilterPreviews(store: self)
    lazy var rendererStats = RendererStats(store: self)
    lazy var workspace = WorkspacePresentation(store: self)
    lazy var edgeReach = EdgeReachCoordinator(store: self)
    lazy var header = HeaderPresentation(store: self)
    lazy var panelMeasurements = PanelMeasurements(store: self)
    lazy var contentDrawers = ContentDrawersPresentation(store: self)
    lazy var projectFiles = ProjectFiles(store: self)
    lazy var windowPresentation = WindowPresentation(store: self)
    lazy var drawingTabs = DrawingTabsController(store: self)
    lazy var recovery = ArtworkRecovery(store: self)
    let scopes = ScopePlots()
    lazy var proof = ProofController(store: self)
    private var paperDirectory: URL?
    lazy var papers = PaperController(store: self, directory: paperDirectory)
    lazy var palettes = PaletteController(store: self)
    lazy var colorEditing = ColorEditingController(store: self)
    lazy var strokeRecording = StrokeRecording(store: self)
    let canvasBar = CanvasBarPresence()
    let notice = CanvasNoticePresence()
    lazy var glass = GlassRegistry(store: self)
    lazy var bubbles = WorkspaceBubbles(store: self)
    var snapshot: SnapshotProjection { ui.snapshot }
    var state: SnapshotProjection { ui.state }
    var documentFile: SnapshotProjection { ui.documentFile }
    var documentTabs: SnapshotProjection { ui.documentTabs }
    var layerTools: SnapshotProjection { ui.layerTools }
    var editingLayer: SnapshotProjection { ui.editingLayer }
    var layerRows: [JSON] { ui.layerRows }
    var displayColors: JSON {
        let mask = layerTools["mask_editing"]["colors"]
        return mask.isNull ? state["colors"] : mask
    }
    var colorPreviewing: Bool { !snapshot["color_preview"]["picker"]["preview"].isNull }
    var colorPanel: JSON { colorPreviewing ? snapshot["color_preview"]["view"] : snapshot["color_panel"] }
    var panelColors: JSON { colorPreviewing ? snapshot["color_preview"]["colors"] : displayColors }
    var colorViewing: JSON {
        JSON(["document_space": displayColors["rgb_space"].raw, "recipe": snapshot["proof_panel"]["recipe"].raw,
              "document_depth": layerTools["mask_editing"].isNull ? snapshot["proof_panel"]["depth"].raw : displayColors["hdr_depth"].raw, "headroom": displayHeadroom, "hdr": snapshot["color_panel"]["hdr"].bool])
    }
    var paintPair: JSON { snapshot["paint_pair"] }
    var workspaceMotion: WorkspaceMotion { ui.workspace }
    var drawingIdentity: String { "\(documentTabs["selected"].uint):\(documentFile["epoch"].uint)" }

    init(platform: UInt32, scene: String = UUID().uuidString, persistence: EditorPersistence = .shared,
        managedWorkspaces: Bool = true, deferLaunch: Bool = false) {
        sessionIdentity = UUID(uuidString: scene)?.uuidString ?? UUID().uuidString
        do {
            let workload = try DrawingWorkloadPlan.configured()
            let storage = workload.map { EditorPersistence(root: $0.persistenceRoot) } ?? persistence
            paperDirectory = storage.locations?.papers
            colorPreferences = ColorPreferencesStore(locations: storage.locations)
            if workload?.chain != nil { projectFiles = ProjectFiles(store: self, dialogs: ChainWorkload.dialogs) }
            launch = { [weak self] screen in
                self?.initialize(platform: platform, scene: scene, storage: storage,
                    usesWorkspaceLibrary: managedWorkspaces && storage.locations != nil, workload: workload, screen: screen)
            }
            if !deferLaunch { start(on: ProjectFiles.screenInfo().map { JSON($0) }) }
        } catch { failure = error.localizedDescription }
        Self.instances.add(self)
    }
    func start(on screen: JSON?) {
        let launch = launch
        self.launch = nil
        launch?(screen)
    }
    private func initialize(platform: UInt32, scene: String, storage: EditorPersistence,
        usesWorkspaceLibrary: Bool, workload: DrawingWorkloadPlan?, screen: JSON?) {
        do {
            #if os(iOS)
            let phone: Bool? = UIDevice.current.userInterfaceIdiom == .phone
            #else
            let phone: Bool? = nil
            #endif
            native = try NativeOwner(platform: platform, persistence: storage, screen: screen,
                traceDuration: workload.map { $0.seconds + ($0.document == nil ? 140 : 240) }, workload: workload?.metadata,
                managedWorkspaces: usesWorkspaceLibrary, phone: phone) { [weak self] delivery, failure in
                DispatchQueue.main.async { self?.receive(delivery, failure) }
            }
            native?.languageInputBusy = { [weak self] in self?.workspace.languageInputBusy == true }
            native?.setScopesReceiver { [weak self] update in DispatchQueue.main.async {
                guard let self, self.drawingIdentity == update.identity else { return }
                self.scopes.receive(update)
            } }
            if usesWorkspaceLibrary, let locations = storage.locations {
                workspaces = WorkspaceController(store: self, directory: locations.workspaces, scene: scene)
            }
            notice.answer = { [weak self] id, accept, action in self?.dispatch(["type": "notice", "id": id, "accept": accept, "action": action ?? NSNull()]) }
            canvasBar.reveal = { [weak self] context, hold in
                self?.dispatch(["type": "reveal_canvas_bar", "context": context.raw, "hold": hold])
            }
            native?.setCanvasBarHoldChanged { [weak self] hold in
                DispatchQueue.main.async { self?.canvasBar.hold(hold) }
            }
            if let workload, workload.chain != nil { drawingWorkload = ChainWorkload(store: self, plan: workload) }
            else if let workload { drawingWorkload = DrawingWorkload(store: self, plan: workload) }
        } catch { failure = error.localizedDescription }
    }
    func receive(_ delivery: NativeDelivery?, _ error: String?) {
        ui.deliver(delivery, error: error,
            displayPoll: { observeDisplayHeadroom?() },
            workspaceWake: { workspaces?.tick() },
            persistence: { status in
                let pending = status["pending"].uint != 0
                if storagePending != pending { storagePending = pending }
                let retry = status["can_retry"].bool
                if canRetryStorage != retry { canRetryStorage = retry }
                let failure = status["error"].isNull ? nil : status["error"].string
                if storageFailure != failure { storageFailure = failure }
            },
            recordError: { error in
                let changed = failure != error
                if changed { NSLog("Capy Canvas native diagnostic: %@", Self.diagnostic(error)) }
                failure = error
                return changed
            },
            applySnapshot: { receive($0) },
            wake: { wake?() })
    }
    private func receive(_ next: SnapshotDelivery) {
        guard ui.accepts(next) else { return }
        let packet = next.packet
        let bootstrapped = !packet["bootstrap"].isNull
        if bootstrapped {
            bootstrap = packet["bootstrap"]; interfaceLanguage = bootstrap["active_tag"].string
            colorPreferences.setLanguage(interfaceLanguage)
            if !packet["catalog"].isNull {
                catalog = packet["catalog"]
                canvasBar.delay = catalog["canvas_bar_reappear_ms"].number / 1000
            }
            if !packet["language_generation"].isNull { languageGeneration = packet["language_generation"].uint }
        }
        let hadRenderer = snapshot.unobserved["gpu_ready"].bool
        let hadCanvas = snapshot.unobserved["canvas_ready"].bool
        let documentEpoch = state.unobserved["document_file"]["epoch"].uint, cursor = navigationCursor
        let update = ui.receive(next)
        if bootstrapped {
            if !packet["workspace_view"].isNull { workspaces?.receiveLanguage(packet["workspace_view"]) }
            palettes.refreshLanguage()
            bootstrapChanged?()
        }
        guard update != .ignored else { return }
        let rendererError = snapshot.unobserved["error"]
        if !rendererError.isNull && lastCanvasDiagnostic != rendererError.string {
            lastCanvasDiagnostic = rendererError.string
            NSLog("Capy Canvas renderer diagnostic: %@", Self.diagnostic(rendererError.string))
        }
        if update == .full || update == .update || update == .reflow {
            let context = state.unobserved["workspace_ready"].bool ? snapshot.unobserved["layout"]["phone"]["edge"].string : "pending"
            if phoneMetricsContext != context { phoneMetricsContext = context; phoneMetricsChanged?() }
        }
        if cursor != navigationCursor { cursorChanged?() }
        let gpuReady = snapshot.unobserved["gpu_ready"].bool
        let canvasReadyNow = snapshot.unobserved["canvas_ready"].bool
        let currentState = state.unobserved
        if ui.refreshesDrawingTabs(next, update: update) { drawingTabs.receive() }
        switch update {
        case .full, .update:
            if hadRenderer != gpuReady || documentEpoch != currentState["document_file"]["epoch"].uint {
                layerThumbnails.reset()
            }
            if hadRenderer != gpuReady {
                filterPreviews.reset()
                if !gpuReady { canvasSubmitted = false }
            }
            if hadRenderer != gpuReady || hadCanvas != canvasReadyNow { bootstrapChanged?() }
            filterPreviews.refresh()
            layerThumbnails.refresh()
            camera.receive(currentState["camera"])
            proof.receive(currentState, gpuReady: gpuReady)
            colorEditing.receive(currentState)
            projectFiles.receive(currentState)
            papers.receive()
            windowPresentation.receive(currentState)
            contentDrawers.refresh()
            workspace.refresh()
            bubbles.refresh()
            if currentState["requests"].array.contains(where: { $0["kind"]["type"].string == "workspace" }) {
                workspaces?.tick()
            }
        case .reflow:
            camera.receive(currentState["camera"])
            contentDrawers.refresh()
            workspace.refresh()
            bubbles.refresh()
        case .workspace, .camera:
            camera.receive(currentState["camera"])
        case .presentation, .search, .ignored: break
        }
        if (update == .full || update == .update || update == .reflow || update == .workspace),
            snapshot.unobserved["workspace_update"].contains("canvas_bar") {
            canvasBar.receive(snapshot.unobserved["workspace_update"]["canvas_bar"])
        }
        cameraRevision = currentState["camera"]["revision"].uint
        notice.publish(currentState["notice"])
        recovery.observe()
    }
    func restartCanvas() {
        guard !restartingCanvas, let native else { return }
        interruptInput?()
        restartingCanvas = true
        canvasSubmitted = false
        bootstrapChanged?()
        native.restartCanvas { [weak self] error in
            DispatchQueue.main.async {
                guard let self else { return }
                self.restartingCanvas = false
                self.failure = error
                self.bootstrapChanged?()
                self.wake?()
            }
        }
    }
    func flushPersistence(cleanExit: Bool = false, _ completion: @escaping @MainActor (Bool) -> Void) {
        guard let native else { completion(false); return }
        // Scene teardown may release its view while this barrier is in flight.
        // Keep the document owner through the final recovery acknowledgement.
        native.flushPersistence { [self] succeeded in DispatchQueue.main.async {
            Task { @MainActor in
                let finish = { [self] (stored: Bool) in
                    self.recovery.flush(cleanExit: cleanExit) { [self] result in
                        completion(succeeded && stored && result); withExtendedLifetime(self) {}
                    }
                }
                if let workspaces = self.workspaces { workspaces.flush(finish) } else { finish(true) }
            }
        } }
    }
    static func flushAll(_ completion: @escaping @MainActor (Bool) -> Void) {
        let stores = instances.allObjects
        guard !stores.isEmpty else { completion(true); return }
        var remaining = stores.count, succeeded = true
        for store in stores {
            store.flushPersistence(cleanExit: true) { result in
                succeeded = succeeded && result; remaining -= 1
                if remaining == 0 { completion(succeeded) }
            }
        }
    }
    static func workspaceOwner(_ owner: String) -> EditorStore? {
        instances.allObjects.first { $0.workspaces?.ready == true && $0.workspaces?.view["owner"].string == owner }
    }
    static func suspendWorkspaces() {
        for store in instances.allObjects {
            store.input(["type": "blur"])
            store.workspaces?.suspend()
            store.flushPersistence { _ in }
        }
    }
    static func resumeWorkspaces() {
        for store in instances.allObjects {
            store.workspaces?.resume()
            store.wake?()
        }
    }
    static func discardSceneSessions(_ identifiers: Set<String>) {
        for store in instances.allObjects where store.systemSceneID.map(identifiers.contains) == true {
            store.workspaces?.close { saved in if !saved { store.workspaces?.detach() } }
        }
    }
    static func detachWorkspaceOwners(_ completion: @escaping @MainActor () -> Void) {
        var remaining = instances.allObjects.compactMap(\.workspaces)
        func next() {
            guard let workspaces = remaining.popLast() else { completion(); return }
            workspaces.detach { next() }
        }
        next()
    }
    func prepareClose(_ completion: @escaping @MainActor (Bool) -> Void) {
        flushPersistence { [self] saved in
            guard saved else { completion(false); return }
            let retire: @MainActor (Bool) -> Void = { [self] saved in
                guard saved else { cancelPreparedClose { completion(false) }; return }
                recovery.close { saved in completion(saved) }
            }
            if let workspaces { workspaces.close(retire) } else { retire(true) }
        }
    }
    func cancelPreparedClose(_ completion: @escaping @MainActor () -> Void = {}) {
        query(["type": "document_tabs", "op": "reset_close"]) { _ in }
        recovery.resume()
        workspaces?.keepOpen()
        completion()
    }
    func dispatch(_ action: JSON, moving: Bool = false, completion: (@MainActor (JSON?) -> Void)? = nil) {
        guard !launchVisible || action["type"].string != "invoke", let native else { completion?(nil); return }
        if action["type"].string == "invoke" && action["command"].string == "search_commands" { reportCommandFocus() }
        let reply: (@Sendable (JSON?) -> Void)? = completion.map { completion in
            { result in DispatchQueue.main.async { completion(result) } }
        }
        native.submit(0, action, moving: moving, completion: reply); wake?()
    }
    func commandFocus() -> String {
        #if os(macOS)
        let editingText = NSApp.keyWindow?.firstResponder is NSText
        #else
        let editingText = FocusedResponder.find() is UITextInput
        #endif
        return editingText ? "text" : palettes.focused ? "palette" : "canvas"
    }
    private func reportCommandFocus() {
        native?.submit(0, JSON(["type": "command_search", "action": ["type": "focus", "focus": commandFocus()]]))
    }
    func dispatch(_ value: [String: Any], moving: Bool = false, completion: (@MainActor (JSON?) -> Void)? = nil) {
        dispatch(JSON(value), moving: moving, completion: completion)
    }
    func edit(_ value: [String: Any], moving: Bool = false, completion: @escaping @MainActor (String?) -> Void) {
        guard let native else { completion("The canvas session is unavailable"); return }
        native.edit(JSON(value), moving: moving) { error in DispatchQueue.main.async { completion(error) } }
        wake?()
    }
    func invoke(_ command: String) { dispatch(["type": "invoke", "command": command]) }
    func layer(_ action: [String: Any]) { dispatch(["type": "layer", "action": action]) }
    func customize(_ action: [String: Any]) { dispatch(["type": "customize", "action": action]) }
    func doubleClickHandle(_ item: JSON) {
        query(["type": "panel_handle_target", "item": item.raw]) { [weak self] group in
            guard let self, !group.isNull else { return }
            self.dispatch(["type": "double_click_panel_handle", "group": group.raw,
                "viewport": self.snapshot["layout"]["viewport"].raw])
        }
    }
    func canvasContactBegan() { layerSwipe.close(); palettes.focused = false; workspace.dismissTransients(at: nil); notice.hide() }
    func input(_ value: [String: Any]) {
        guard !launchVisible || value["type"] as? String == "blur" else { return }
        if value["type"] as? String == "blur" { bubbles.input.cancel(); bubbles.closeMenu(); interruptInput?(); workspace.headerHeld = false; workspace.dismissTransients(at: nil) }
        if value["type"] as? String == "key", let key = value["key"] as? String,
           let modifiers = value["modifiers"] as? [String: Any],
           palettes.key(key, pressed: value["pressed"] as? Bool == true,
               command: modifiers["command"] as? Bool == true, shift: modifiers["shift"] as? Bool == true) { return }
        if value["type"] as? String == "key", value["key"] as? String == "escape", value["pressed"] as? Bool == true {
            workspace.dismissTransients(at: nil)
        }
        if value["type"] as? String == "key", value["pressed"] as? Bool == true,
           (value["modifiers"] as? [String: Any])?["command"] as? Bool == true { reportCommandFocus() }
        semanticInput(JSON(value))
    }
    func semanticInput(_ value: JSON, completion: (@MainActor (JSON) -> Void)? = nil) {
        guard let native else { completion?(JSON()); return }
        native.input(value) { result in
            DispatchQueue.main.async { completion?(result ?? JSON()) }
        }
        wake?()
    }
    /// A captured chord is a complete input pair; closing its sheet cannot leave
    /// a held key in the canvas interaction state.
    func captureShortcut(key: String, latin: String? = nil, command: Bool, shift: Bool, alt: Bool) {
        guard !snapshot["preferences"]["capture"].isNull else { return }
        for pressed in [true, false] {
            input(["type": "key", "key": key, "latin": latin as Any? ?? NSNull(), "pressed": pressed, "repeat": false,
                "modifiers": ["command": command, "shift": shift, "alt": alt]])
        }
    }
    func command(_ id: String) -> JSON { ui.command(id) }
    func panel(_ id: String) -> JSON { ui.panel(id) }
    func applicationMenu(_ id: String) -> JSON { ui.applicationMenu(id) }
    func query(_ value: [String: Any], completion: @escaping @MainActor (JSON) -> Void) {
        guard let native else { completion(JSON()); return }
        native.submit(2, JSON(value)) { result in DispatchQueue.main.async { completion(result ?? JSON()) } }
    }
    func toolbarStamp(_ context: JSON = JSON(), knownRequest: UInt64?, completion: @escaping @MainActor (NativeBrushStamp?) -> Void) {
        guard let native else { completion(nil); return }
        native.toolbarStamp(context, knownRequest: knownRequest) { result in DispatchQueue.main.async { completion(result) } }
    }
    func headerAction(_ value: [String: Any], completion: @escaping @MainActor () -> Void) {
        guard let native else { completion(); return }
        native.headerAction(JSON(value)) { DispatchQueue.main.async { completion() } }
        wake?()
    }
    func resolveNumber(_ control: JSON, value: Double, operation: [String: Any]) throws -> JSON {
        try NativeTextContext.number(control, value: value, operation: operation, language: interfaceLanguage)
    }
}

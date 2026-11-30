import SwiftUI
import UniformTypeIdentifiers

private func titleBarTabDragMovesWindow(_ translation: CGPoint) -> Bool {
    guard let request = try? JSON(["op": "tab_drag", "delta": [Double(translation.x), Double(translation.y)]]).encoded(),
          let reply = request.withCString({ takeNativeText(capy_apple_header_frame($0)) }) else { return false }
    return (try? JSON.decode(reply))?.bool == true
}

@MainActor final class DrawingTabsController: ObservableObject {
    @Published private(set) var view = JSON()
    @Published private(set) var busy = false
    @Published var presented = false
    private weak var store: EditorStore?
    var common: JSON { store?.bootstrap["common"] ?? JSON() }
    var copy: JSON { store?.catalog["native_copy"]["header"] ?? JSON() }
    private var request: UInt64?
    private(set) var closingWindow = false
    private(set) var closedForWindow: UInt64?
    private var closeCaptions: [UInt64: String] = [:]
    private var captionLanguage = ""
    private var closeTitles: [UInt64: String] = [:]
    func closeCaption(_ id: UInt64) -> String { closeCaptions[id] ?? "" }
    init(store: EditorStore) { self.store = store }
    var rows: [JSON] { view["tabs"].array }
    func showsStrip(width: CGFloat) -> Bool { rows.count > 1 && width / CGFloat(rows.count) >= 140 }
    var selected: UInt64 { view["selected"].uint }
    private let selectedDescriptionSignal = SnapshotSignal()
    private var selectedDescriptionValue = ""
    var selectedDescription: String {
        selectedDescriptionSignal.read()
        return selectedDescriptionValue
    }
    private var descriptionKey: [String] = []
    func receive() {
        guard let store else { return }
        let tab = store.state.unobserved["tabs"][0]
        let key = [store.interfaceLanguage, tab.isNull ? "null" : "tab", tab["title"].string, String(tab["width"].uint), String(tab["height"].uint)]
        if key != descriptionKey {
            descriptionKey = key
            let nextDescription = tab.isNull ? "" : NativeTextContext.caption(["type": "drawing_title", "title": tab["title"].string,
                "width": tab["width"].uint, "height": tab["height"].uint], language: store.interfaceLanguage)
            if nextDescription != selectedDescriptionValue {
                objectWillChange.send()
                selectedDescriptionValue = nextDescription
                selectedDescriptionSignal.publish()
            }
        }
        let next = store.snapshot.unobserved["document_tabs"].replacing("session_stamps", with: JSON())
        if captionLanguage != store.interfaceLanguage || !SnapshotProjection.equal(view.raw, next.raw) {
            if captionLanguage != store.interfaceLanguage { closeTitles = [:]; captionLanguage = store.interfaceLanguage }
            view = next
            var captions: [UInt64: String] = [:]
            var titles: [UInt64: String] = [:]
            for row in rows {
                let id = row["id"].uint, title = row["title"].string
                titles[id] = title
                captions[id] = closeTitles[id] == title ? closeCaptions[id]
                    : NativeTextContext.caption(["type": "close_drawing", "title": title], language: store.interfaceLanguage)
            }
            closeTitles = titles; closeCaptions = captions
        }
        if let closed = closedForWindow, !busy, !store.projectFiles.busy, !rows.isEmpty, !rows.contains(where: { $0["id"].uint == closed }) {
            closedForWindow = nil
            closeCurrent()
        }
        guard let command = store.state["requests"].array.first(where: { ["drawings", "adjacent_drawing", "select_drawing"].contains($0["kind"]["type"].string) }) else { request = nil; return }
        guard request != command["id"].uint else { return }
        request = command["id"].uint
        store.dispatch(["type": "complete_request", "id": command["id"].uint, "error": NSNull()])
        if command["kind"]["type"].string == "drawings" { presented = true }
        else if command["kind"]["type"].string == "select_drawing" {
            let kind = command["kind"]
            if kind["close"].bool { close(kind["id"].uint) } else { select(kind["id"].uint) }
        } else { adjacent(command["kind"]["forward"].bool) }
    }
    func select(_ id: UInt64, completion: @escaping (Bool) -> Void = { _ in }) {
        guard let store, let native = store.native, !busy, !store.projectFiles.busy else { completion(false); return }
        if id == selected { completion(true); return }
        busy = true
        native.prepareDocumentSwitch { [weak self] error in DispatchQueue.main.async {
            guard let self else { completion(false); return }
            guard error == nil else { self.busy = false; store.projectFiles.error = error; completion(false); return }
            native.switchDocument(id) { [weak self] error in DispatchQueue.main.async {
                guard let self else { completion(false); return }
                self.busy = false
                if let error { store.projectFiles.error = error } else { store.recovery.checkpoint() }
                store.wake?(); completion(error == nil)
            } }
        } }
    }
    func adjacent(_ forward: Bool) {
        store?.query(["type": "document_tabs", "op": "adjacent", "forward": forward]) { [weak self] id in
            if !id.isNull { self?.select(id.uint) }
        }
    }
    func edit(_ value: [String: Any]) {
        guard !busy else { return }
        store?.query(["type": "document_tabs"].merging(value) { _, v in v }) { _ in }
    }
    func drop(id: UInt64, hits: [[String: Any]], point: CGPoint, vertical: Bool, commit: Bool = false, completion: @escaping (JSON) -> Void = { _ in }) {
        store?.query(["type": "document_tabs", "op": "drop", "id": id, "commit": commit, "hits": hits, "point": [point.x, point.y], "vertical": vertical], completion: completion)
    }
    func slide(id: UInt64, hits: [[String: Any]], clip: CGRect, press: CGPoint, point: CGPoint, commit: Bool = false, completion: @escaping (JSON) -> Void) {
        store?.query(["type": "document_tabs", "op": "slide", "id": id, "commit": commit, "hits": hits,
            "clip": ["x": clip.minX, "y": clip.minY, "width": clip.width, "height": clip.height],
            "press": [press.x, press.y], "point": [point.x, point.y]], completion: completion)
    }
    func close(_ id: UInt64) {
        presented = false
        select(id) { [weak self] selected in
            guard selected, let self, let store else { return }
            store.projectFiles.confirmCurrentClose { [weak self] allowed in if allowed { self?.closeApproved() } }
        }
    }
    func closeWindowDrawings() {
        presented = false
        closingWindow = true
        closeCurrent()
    }
    func endWindowClose() { closingWindow = false; closedForWindow = nil }
    private func closeCurrent() {
        guard let store else { closingWindow = false; return }
        store.projectFiles.confirmCurrentClose { [weak self] allowed in
            guard let self else { return }
            if allowed { closeApproved() } else { closingWindow = false }
        }
    }
    func closeApproved() {
        guard let store, !busy else { closingWindow = false; return }
        if rows.count <= 1 {
            busy = true
            store.recovery.retire { [weak self] saved in
                self?.busy = false
                if saved { self?.closingWindow = true; store.projectFiles.closeWindow?() }
                else {
                    self?.closingWindow = false
                    store.cancelPreparedClose()
                    store.projectFiles.error = store.recovery.failure ?? store.bootstrap["recovery"]["close_save_failed"].string
                }
            }
            return
        }
        busy = true
        let id = selected, recovery = store.recovery
        store.native?.switchDocument(0, closing: true, removing: { done in DispatchQueue.main.async {
            recovery.removeDrawing(id) { done($0) }
        } }) { [weak self] error in DispatchQueue.main.async {
                guard let self else { return }
                self.busy = false
                if let error { store.projectFiles.error = error; self.closingWindow = false }
                else {
                    store.projectFiles.forgetDocument(id)
                    if self.closingWindow { self.closedForWindow = id }
                }
                recovery.flush { _ in }
                store.wake?()
        } }
    }

}

struct DrawingFrame: Equatable {
    var body = CGRect.zero
    var grip = CGRect.zero
    var close = CGRect.zero
}
private struct DrawingFrames: PreferenceKey {
    static var defaultValue: [UInt64: DrawingFrame] { [:] }
    static func reduce(value: inout [UInt64: DrawingFrame], nextValue: () -> [UInt64: DrawingFrame]) {
        value.merge(nextValue()) { a, b in DrawingFrame(body: b.body == .zero ? a.body : b.body,
            grip: b.grip == .zero ? a.grip : b.grip, close: b.close == .zero ? a.close : b.close) }
    }
}
private struct DrawingMeasure: ViewModifier {
    let id: UInt64
    var part: WritableKeyPath<DrawingFrame, CGRect> = \.body
    func body(content: Content) -> some View {
        content.background(GeometryReader { geometry in
            let rect = geometry.frame(in: .named("drawing-tabs"))
            let frame = { var frame = DrawingFrame(); frame[keyPath: part] = rect; return frame }()
            Color.clear.preference(key: DrawingFrames.self, value: [id: frame])
        })
    }
}
@MainActor final class DrawingTabInteraction: ObservableObject, NativeReorderModel {
    let contact = ReorderContact()
    var viewport = CGRect.zero
    var enabled = true
    var vertical = false
    var frames: [UInt64: DrawingFrame] = [:]
    weak var controller: DrawingTabsController?
    @Published var dragged: UInt64?
    @Published var before: JSON?
    @Published var slide: JSON?
    @Published var menu: UInt64?
    private var motion: UInt64 = 0
    private var press = CGPoint.zero
    private var hits: [[String: Any]] {
        frames.map { id, f in ["id": id, "bounds": ["x": f.body.minX, "y": f.body.minY, "width": f.body.width, "height": f.body.height]] }
    }
    private var orderedHits: [[String: Any]] {
        (controller?.rows ?? []).compactMap { row in
            frames[row["id"].uint].map { f in ["id": row["id"].uint, "bounds": ["x": f.body.minX, "y": f.body.minY, "width": f.body.width, "height": f.body.height]] }
        }
    }
    private var strip: CGRect { frames.values.map(\.body).reduce(CGRect.null) { $0.union($1) } }
    func cancel() { contact.cancel(); dragged = nil; before = nil; slide = nil; menu = nil; motion &+= 1 }
    func settle() {
        guard slide != nil, !contact.dragging else { return }
        withTransaction(Transaction(animation: nil)) { dragged = nil; slide = nil }
    }
    func acceptsContext(at point: CGPoint) -> Bool { enabled && viewport.contains(point) && frames.values.contains { $0.body.contains(point) } }
    func context(at point: CGPoint) { if acceptsContext(at: point) { menu = frames.first { $0.value.body.contains(point) }?.key } }
    func source(at point: CGPoint) -> ReorderTarget? {
        guard enabled, viewport.contains(point), let (id, frame) = frames.first(where: { $0.value.body.contains(point) }), !frame.close.contains(point) else { return nil }
        menu = nil
        #if os(macOS)
        let movesWindow: ((CGPoint) -> Bool)? = vertical ? nil : titleBarTabDragMovesWindow
        #else
        let movesWindow: ((CGPoint) -> Bool)? = nil
        #endif
        return ReorderTarget(id: String(id), surface: !vertical || frame.grip.contains(point) ? .handle : .row,
            valid: { [weak self] _ in self?.enabled == true && self?.controller?.rows.contains { $0["id"].uint == id } == true },
            openContext: { [weak self] in self?.menu = id }, closeContext: { [weak self] in self?.menu = nil },
            begin: { [weak self] p in self?.dragged = id; self?.press = p }, move: { [weak self] p in self?.move(id, p) },
            finish: { [weak self] p in
                guard let self else { return }
                motion &+= 1
                if !vertical {
                    controller?.slide(id: id, hits: orderedHits, clip: strip, press: press, point: p, commit: true) { [weak self] preview in
                        guard let self else { return }
                        guard preview["attached"].bool else { dragged = nil; slide = nil; return }
                        if preview["in_place"].bool { controller?.select(id) }
                        slide = preview
                        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.settle() }
                    }
                    return
                }
                dragged = nil; before = nil
                guard viewport.contains(p) else { return }
                controller?.drop(id: id, hits: hits, point: p, vertical: vertical, commit: true)
            }, cancel: { [weak self] in self?.dragged = nil; self?.before = nil; self?.slide = nil; self?.motion &+= 1 },
            movesWindow: movesWindow)
    }
    private func move(_ id: UInt64, _ point: CGPoint) {
        motion &+= 1; let token = motion
        if !vertical {
            controller?.slide(id: id, hits: orderedHits, clip: strip, press: press, point: point) { [weak self] preview in
                guard let self, motion == token, dragged == id else { return }
                slide = preview.isNull ? nil : preview
            }
            return
        }
        guard viewport.contains(point) else { before = nil; return }
        controller?.drop(id: id, hits: hits, point: point, vertical: vertical) { [weak self] target in
            guard let self, motion == token, dragged == id else { return }
            before = target.isNull ? nil : target["before"]
        }
    }
    var marker: CGRect? {
        guard let before else { return nil }
        let bounds: CGRect?
        if before.isNull { bounds = frames.values.map(\.body).max { vertical ? $0.maxY < $1.maxY : $0.maxX < $1.maxX } }
        else { bounds = frames[before.uint]?.body }
        guard let b = bounds else { return nil }
        return vertical ? CGRect(x: b.minX, y: (before.isNull ? b.maxY : b.minY) - 1, width: b.width, height: 2)
            : CGRect(x: (before.isNull ? b.maxX : b.minX) - 1, y: b.minY, width: 2, height: b.height)
    }
}

#if os(macOS)
private let macTitleBar = true
#else
private let macTitleBar = false
#endif

struct DrawingTabsHeader: View {
    @ObservedObject var store: EditorStore
    @ObservedObject var tabs: DrawingTabsController
    let width: CGFloat
    var tile: CGFloat = 36
    var gap: CGFloat = 2
    @Environment(\.editorPalette) private var palette
    var body: some View {
        Group {
            if tabs.showsStrip(width: width) {
                DrawingTabList(store: store, tabs: tabs, vertical: false, tile: tile, gap: gap)
                    .glassSurface(SquircleShape(tile / 2), fill: palette.chromeSurface)
            } else if tabs.rows.count < 2, macTitleBar {
                Text(tabs.selectedDescription).lineLimit(1).fontWeight(.semibold).padding(.horizontal, 8)
                    .frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle())
                    .accessibilityIdentifier("document-title").help(tabs.selectedDescription)
            } else {
                Button { tabs.presented = true } label: {
                    HStack(spacing: 5) {
                        if tabs.rows.count > 1 {
                            Text(tabs.rows.first { $0["id"].uint == tabs.selected }?["title"].string ?? store.catalog["document_delivery_copy"]["untitled"].string).lineLimit(1)
                            Image(systemName: "chevron.down").font(.caption)
                        } else { Text(tabs.selectedDescription).lineLimit(1) }
                    }.fontWeight(.semibold).padding(.horizontal, 8).frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle())
                }.buttonStyle(HeaderButtonStyle(radius: tile / 2)).accessibilityIdentifier("document-title")
                    .accessibilityValue(tabs.selectedDescription).help(tabs.selectedDescription)
            }
        }.modifier(DrawingOpenDrop(store: store))
    }
}

private struct DrawingTabList: View {
    @ObservedObject var store: EditorStore
    @ObservedObject var tabs: DrawingTabsController
    let vertical: Bool
    var tile: CGFloat = 36
    var gap: CGFloat = 2
    @StateObject private var interaction = DrawingTabInteraction()
    @Environment(\.editorPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private func offset(_ id: UInt64, _ index: Int) -> CGFloat {
        guard !vertical, let slide = interaction.slide else { return 0 }
        if interaction.dragged == id { return slide["bounds"]["x"].number - (interaction.frames[id]?.body.minX ?? 0) }
        return slide["offsets"][index].number
    }
    var body: some View {
        let layout = vertical ? AnyLayout(VStackLayout(spacing: 2)) : AnyLayout(HStackLayout(spacing: gap))
        layout {
            ForEach(Array(tabs.rows.enumerated()), id: \.element.drawingID) { index, row in
                let id = row["id"].uint
                Group {
                    if vertical {
                        HStack(spacing: 5) {
                            SharedIcon(name: "grip").frame(width: 24, height: 44).contentShape(Rectangle())
                                .modifier(DrawingMeasure(id: id, part: \.grip)).accessibilityLabel(store.catalog["native_copy"]["header"]["move_drawing"].string)
                            pick(row, alignment: .leading)
                            close(row).buttonStyle(.plain).frame(width: 24, height: 44)
                        }.padding(.horizontal, 7).frame(height: 48)
                    } else {
                        ZStack(alignment: .trailing) {
                            pick(row, alignment: .center).padding(.horizontal, tile / 2 + 12)
                            close(row).buttonStyle(DrawingCloseStyle()).frame(width: 24, height: 24)
                                .padding(.trailing, max(0, tile / 2 - 12))
                        }.frame(maxHeight: .infinity)
                    }
                }
                    .modifier(DrawingTabBackground(selected: id == tabs.selected, vertical: vertical, radius: tile / 2))
                    .opacity(vertical && interaction.dragged == id ? 0.4 : 1)
                    .modifier(DrawingMeasure(id: id))
                    .offset(x: offset(id, index))
                    .animation(interaction.dragged == id || reduceMotion ? nil : .timingCurve(0, 0, 0.58, 1, duration: 0.12), value: offset(id, index))
                    .zIndex(interaction.dragged == id ? 1 : 0)
                    .editorPopover(isPresented: Binding(get: { interaction.menu == id }, set: { if !$0 { interaction.menu = nil } })) {
                        VStack(alignment: .leading) {
                            Button(store.catalog["native_copy"]["header"]["move_earlier"].string) { tabs.edit(["op":"step", "id":id,"forward":false]); interaction.menu = nil }
                            Button(store.catalog["native_copy"]["header"]["move_later"].string) { tabs.edit(["op":"step", "id":id,"forward":true]); interaction.menu = nil }
                            Button(store.catalog["native_copy"]["header"]["close_drawing"].string) { interaction.menu = nil; tabs.close(id) }
                        }.padding(12)
                    }
            }
        }.coordinateSpace(name: "drawing-tabs")
            .background(NativeReorderInput(model: interaction))
            .onPreferenceChange(DrawingFrames.self) { interaction.frames = $0 }
            .onAppear { update() }.onChange(of: tabs.view.stableKey) { _, _ in update(); interaction.settle() }
            .onChange(of: tabs.busy) { _, _ in update() }.onDisappear { interaction.cancel() }
            .overlay(alignment: .topLeading) {
                if let marker = interaction.marker { Rectangle().fill(palette.accent).frame(width: marker.width, height: marker.height).offset(x: marker.minX, y: marker.minY).allowsHitTesting(false) }
            }
            .modifier(EditorScrollActivity { if !interaction.contact.held && !interaction.contact.dragging { interaction.cancel() } })
    }
    private func pick(_ row: JSON, alignment: Alignment) -> some View {
        let id = row["id"].uint
        return Button {
            guard !interaction.contact.consumeClick() else { return }
            tabs.select(id) { if $0 && vertical { tabs.presented = false } }
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(row["title"].string + (row["modified"].bool ? " •" : "")).fontWeight(.bold).lineLimit(1)
                if vertical { Text(row["location"].string).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
            }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: alignment).contentShape(Rectangle())
        }.buttonStyle(.plain).help(row["location"].string)
            .accessibilityIdentifier("drawing-tab-\(id)").accessibilityAddTraits(id == tabs.selected ? .isSelected : [])
            .accessibilityValue(id == tabs.selected ? tabs.selectedDescription : row["location"].string)
    }
    private func close(_ row: JSON) -> some View {
        let id = row["id"].uint
        return Button { tabs.close(id) } label: { SharedIcon(name: "close-document", size: 16).frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle()) }
            .accessibilityLabel(tabs.closeCaption(id)).accessibilityIdentifier("drawing-close-\(id)")
            .modifier(DrawingMeasure(id: id, part: \.close))
    }
    private func update() {
        interaction.controller = tabs; interaction.vertical = vertical
        interaction.enabled = !tabs.busy && !store.projectFiles.busy
        if interaction.contact.target != nil { _ = interaction.contact.validate() }
    }
}
private extension JSON { var drawingID: UInt64 { self["id"].uint } }

private struct DrawingTabBackground: ViewModifier {
    let selected: Bool
    let vertical: Bool
    let radius: CGFloat
    @State private var hovering = false
    @Environment(\.editorPalette) private var palette
    func body(content: Content) -> some View {
        content.background {
            if vertical {
                SquircleShape.control.fill(selected ? palette.active : Color.primary.opacity(0.035))
            } else {
                ZStack {
                    if selected { SquircleShape(radius).fill(palette.glassDocumentTab) }
                    if hovering { SquircleShape(radius).fill(palette["text"].opacity(selected ? 0.03 : 0.07)) }
                }
            }
        }.onHover { hovering = $0 }
    }
}

private struct DrawingCloseStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { Face(configuration: configuration) }
    private struct Face: View {
        let configuration: Configuration
        @State private var hovering = false
        @Environment(\.isEnabled) private var enabled
        @Environment(\.editorPalette) private var palette
        var body: some View {
            configuration.label.background {
                if enabled && (configuration.isPressed || hovering) {
                    Circle().fill(palette["text"].opacity(configuration.isPressed ? 0.16 : 0.10))
                }
            }.opacity(enabled ? 1 : 0.38).onHover { hovering = $0 }
        }
    }
}

struct DrawingTabsPresentation: ViewModifier {
    @ObservedObject var store: EditorStore
    @ObservedObject var tabs: DrawingTabsController
    func body(content: Content) -> some View {
        content.allowsHitTesting(!tabs.busy).overlay {
            if tabs.busy { ProgressView(store.catalog["document_delivery_copy"]["switching_drawing"].string).padding(20).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12)) }
        }.editorSheet(store: store, intent: tabs.view["dialog"], isPresented: $tabs.presented) {
            DrawingSelectorForm(store: store, tabs: tabs)
        }
    }
}

private struct DrawingSelectorForm: View {
    @ObservedObject var store: EditorStore
    @ObservedObject var tabs: DrawingTabsController
    @Environment(\.editorDialogPage) private var page
    var body: some View {
        VStack(spacing: 0) {
            if page {
                EditorPageHeader(intent: tabs.view["dialog"], title: tabs.copy["drawings"].string,
                    identifier: "drawing-selector", cancel: { tabs.presented = false })
            }
            VStack(alignment: .leading, spacing: 12) {
                if !page { Text(tabs.copy["drawings"].string).font(.headline) }
                EditorScrollView { DrawingTabList(store: store, tabs: tabs, vertical: true) }
                if !tabs.view["storage_error"].isNull { Text(tabs.view["storage_error"].string).foregroundStyle(.red) }
                HStack {
                    Button(tabs.copy["undo_order"].string) { tabs.edit(["op":"history","redo":false]) }.disabled(!tabs.view["can_undo"].bool)
                    Button(tabs.copy["redo_order"].string) { tabs.edit(["op":"history","redo":true]) }.disabled(!tabs.view["can_redo"].bool)
                    if !page {
                        Spacer(); Button(store.bootstrap["common"]["done"].string) { tabs.presented = false }.keyboardShortcut(.cancelAction)
                    }
                }
            }.padding(20)
        }.modifier(EditorDialogFrame(minWidth: 340, idealWidth: 480, minHeight: 260, idealHeight: 440))
            .modifier(EditorFittedPresentation()).modifier(EditorPopupPresentation()).modifier(EditorPopoverHost())
            .accessibilityElement(children: .contain).accessibilityIdentifier("drawing-selector")
            .onNativeTextKey(.escape) {
                guard DialogUI.resolve(["kind": "escape", "subpage": false, "search_focused": false, "search_has_text": false]).string == "cancel" else { return .ignored }
                tabs.presented = false; return .handled
            }
    }
}

private struct DrawingOpenDrop: ViewModifier {
    @ObservedObject var store: EditorStore
    func body(content: Content) -> some View {
        content.onDrop(of: [UTType.fileURL, .capyProject] + UTType.capyPhotoTypes, isTargeted: nil) { providers in
            guard !store.projectFiles.busy, !store.drawingTabs.busy else { return false }
            let items = providers.compactMap(PhotoItem.drawingProvider)
            guard !items.isEmpty else { return false }
            store.projectFiles.openItems(items); return true
        }
    }
}

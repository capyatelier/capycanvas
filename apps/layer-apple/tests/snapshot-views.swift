// Actual SwiftUI body invalidation and rendered-value propagation. No XCTest,
// visible editor, GPU, native menu automation or artist persistence is involved.
import AppKit
import SwiftUI

@MainActor private final class ViewProbe {
    var bodies: [String: Int] = [:]
    var rendered: [String: String] = [:]
}
@MainActor private final class Subscriber {
    var stream = SnapshotStream()
    let model = EditorSnapshotState()
    private var namespace = 0
    init() { stream.restart() }
    func full(_ packet: JSON) { send(packet.replacing("namespace", with: JSON(namespace))) }
    func send(_ packet: JSON) { model.receive(try! stream.receive(packet)) }
    func send(_ text: String) { send(try! JSON.decode(text)) }
}
private struct RenderedValue: NSViewRepresentable {
    let name: String, value: String
    let probe: ViewProbe
    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ view: NSView, context: Context) { probe.rendered[name] = value }
}
private struct Readout: View {
    let name: String, probe: ViewProbe
    let read: () -> String
    var body: some View {
        probe.bodies[name, default: 0] += 1
        return RenderedValue(name: name, value: read(), probe: probe).frame(width: 40, height: 30)
    }
}
private struct EditorReadouts: View {
    let model: EditorSnapshotState, probe: ViewProbe
    var body: some View {
        if model.state.isNull { RenderedValue(name: "loading", value: "yes", probe: probe) }
        else {
            HStack {
                Readout(name: "undo", probe: probe) { String(model.command("undo")["enabled"].bool) }
                Readout(name: "color", probe: probe) { model.panel("color")["label"].string }
                Readout(name: "menu", probe: probe) { String(model.applicationMenu("edit")["enabled"].bool) }
                Readout(name: "layout", probe: probe) { String(model.snapshot["layout"]["width"].number) }
                // The parent only passes a reader. A child invalidated later
                // must fetch current data without needing its parent to rebuild.
                Readout(name: "camera", probe: probe) { [fields = model.state] in String(fields["camera"]["zoom"].number) }
                Readout(name: "group", probe: probe) { String(model.workspace.position(7)["x"].uint) }
                Readout(name: "other-group", probe: probe) { model.workspace.position(8).stableKey }
                Readout(name: "tab-visible", probe: probe) { model.workspace.tabIdentity.stableKey }
                Readout(name: "preview", probe: probe) { model.workspace.tab.stableKey }
                Readout(name: "header-tabs", probe: probe) { String(model.documentTabs["tabs"].array.count) }
                Readout(name: "tab-selected", probe: probe) { String(model.documentTabs["selected"].uint) }
                Readout(name: "context-epoch", probe: probe) { String(model.documentFile["epoch"].uint) }
                Readout(name: "tool-context", probe: probe) { "\(model.layerTools["tool"].string):\(model.editingLayer["id"].uint):\(model.editingLayer["mask_selected"].bool)" }
                Readout(name: "size-dialog", probe: probe) { String(model.layerTools["canvas_size"].isNull) }
                Readout(name: "layers", probe: probe) { model.layerRows.map { $0["name"].string }.joined(separator: ",") }
            }
        }
    }
}

@main struct SnapshotViewChecks {
    @MainActor static func main() async throws {
        _ = NSApplication.shared
        NSApp.setActivationPolicy(.prohibited)
        let subscriber = Subscriber(), model = subscriber.model, probe = ViewProbe()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 100),
                              styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: EditorReadouts(model: model, probe: probe))
        defer { window.contentView = nil; window.close() }
        func settle() async throws {
            for _ in 0..<8 {
                window.contentView?.layoutSubtreeIfNeeded()
                try await Task.sleep(for: .milliseconds(5))
            }
        }
        func wait(_ name: String, _ expected: String) async throws {
            let deadline = Date().addingTimeInterval(5)
            while probe.rendered[name] != expected {
                guard Date() < deadline else { throw NSError(domain: "Missing rendered \(name): \(probe.rendered)", code: 1) }
                try await settle()
            }
            try await settle()
        }
        func snapshot(_ enabled: Bool, color: String = "Color") -> JSON {
            JSON(["state": ["commands": [["id": "undo", "enabled": enabled]], "camera": ["zoom": 1]],
                  "panels": [["id": "color", "label": color]],
                  "application_menus": [["id": "edit", "enabled": enabled]], "layout": ["width": 1200]])
        }
        try await wait("loading", "yes")
        subscriber.full(snapshot(false))
        try await wait("undo", "false")
        precondition(probe.rendered["color"] == "Color" && probe.rendered["menu"] == "false")
        let initial = probe.bodies
        subscriber.full(snapshot(true))
        try await wait("undo", "true"); try await wait("menu", "true")
        precondition(probe.bodies["undo"]! > initial["undo"]! && probe.bodies["menu"]! > initial["menu"]!)
        precondition(probe.bodies["color"] == initial["color"] && probe.bodies["layout"] == initial["layout"]
                     && probe.bodies["camera"] == initial["camera"], "Command updates must not rebuild unrelated bodies")
        let beforeCamera = probe.bodies
        subscriber.send(JSON(["camera": ["zoom": 2], "revision": 3]))
        try await wait("camera", "2.0")
        for name in ["undo", "color", "menu", "layout"] { precondition(probe.bodies[name] == beforeCamera[name]) }
        let beforeNoOp = probe.bodies
        subscriber.full(try JSON.decode(model.snapshot.json.encoded()))
        try await settle()
        precondition(probe.bodies == beforeNoOp, "An equivalent full snapshot must not rebuild any body")
        subscriber.full(snapshot(true, color: "Colour"))
        try await wait("color", "Colour")
        func motion(_ revision: Int, _ x: Int) -> JSON {
            JSON(["revision": revision, "model_revision": 10,
                  "drag": ["group": ["id": 7, "bounds": ["x": x]],
                           "tab": ["group": 7, "panel": "color", "preview": ["x": x]]]])
        }
        subscriber.full(snapshot(true, color: "Colour").replacing("workspace_update", with: motion(10, 100)))
        try await wait("group", "100")
        let beforeMotion = probe.bodies
        for x in 101...110 {
            subscriber.send(JSON(["workspace_update": motion(x, x).raw]))
            try await wait("group", String(x))
        }
        precondition(probe.bodies["group"]! >= beforeMotion["group"]! + 10 && probe.bodies["preview"]! >= beforeMotion["preview"]! + 10)
        for name in ["undo", "color", "menu", "layout", "camera", "other-group", "tab-visible"] {
            precondition(probe.bodies[name] == beforeMotion[name], "Motion rebuilt unrelated body: \(name)")
        }
        let beforeRejected = probe.bodies
        subscriber.send(JSON(["workspace_update": motion(109, 999).raw, "camera": ["zoom": 99]]))
        try await settle()
        precondition(probe.bodies == beforeRejected, "A stale motion packet must not alter any rendered value")
        subscriber.full(JSON([
            "state": ["revision": 19, "document_file": ["revision": 7, "epoch": 1],
                      "layer_tools": ["tool": "brush", "canvas_size": NSNull(), "editing_layer": ["id": 1, "mask_selected": false, "paint_revision": 7]],
                      "layers": [["id": 1, "name": "Ink", "paint_revision": 7]],
                      "commands": [["id": "undo", "enabled": true]], "camera": ["zoom": 2]],
            "panels": [["id": "color", "label": "Colour"]],
            "application_menus": [["id": "edit", "enabled": true]],
            "layout": ["width": 1200],
            "workspace_update": ["revision": 11, "model_revision": 11, "content_revision": 11, "drag": NSNull()],
            "document_tabs": ["selected": 1, "tabs": [["id": 1, "title": "Sketch"]], "session_stamps": [["id": 1, "stamp": ["checkpoint": 7, "revision": 7]]]]
        ]))
        try await settle()
        let beforeSteady = probe.bodies
        subscriber.send(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],8],[["document_tabs","session_stamps","0","stamp","revision"],8],[["state","document_file","revision"],8],[["state","layer_tools","editing_layer","paint_revision"],8],[["state","layers","0","paint_revision"],8],[["state","revision"],20],[["workspace_update","content_revision"],12],[["workspace_update","model_revision"],12],[["workspace_update","revision"],12]]}"#)
        try await settle()
        for name in ["undo", "color", "menu", "layout", "camera", "group", "other-group", "tab-visible", "preview", "header-tabs", "tab-selected", "context-epoch", "tool-context", "size-dialog", "layers"] {
            precondition(probe.bodies[name] == beforeSteady[name], "Steady lift rebuilt \(name)")
        }
        subscriber.send(#"{"model_update":[[["document_tabs","tabs"],[{"id":1,"title":"Sketch"},{"id":2,"title":"Study"}]],[["state","document_file","epoch"],2],[["state","layer_tools","editing_layer","id"],2],[["state","layers","0","name"],"Linework"]]}"#)
        try await wait("header-tabs", "2")
        try await wait("context-epoch", "2")
        try await wait("tool-context", "brush:2:false")
        try await wait("layers", "Linework")
        precondition(probe.bodies["header-tabs"]! > beforeSteady["header-tabs"]!)
        precondition(probe.bodies["context-epoch"]! > beforeSteady["context-epoch"]!)
        precondition(probe.bodies["tool-context"]! > beforeSteady["tool-context"]!)
        precondition(probe.bodies["layers"]! > beforeSteady["layers"]!)
        precondition(probe.bodies["size-dialog"] == beforeSteady["size-dialog"])
        let beforeSwitch = probe.bodies
        subscriber.send(#"{"model_update":[[["document_tabs","selected"],2]]}"#)
        try await wait("tab-selected", "2")
        precondition(probe.bodies["tab-selected"]! > beforeSwitch["tab-selected"]!
            && probe.bodies["header-tabs"] == beforeSwitch["header-tabs"])
        try await checkEditorHeaderRemeasure()
        print("SwiftUI snapshot views passed: initial publication, command/menu changes, unchanged bodies, camera patches, steady lifts and no-op snapshots")
        print("SwiftUI workspace motion passed: ten rendered movements without rebuilding controls, other groups or tab visibility")
    }

    @MainActor private static func checkEditorHeaderRemeasure() async throws {
        var languageError: UInt64 = 0
        let languages = DispatchQueue.global().sync {
            #"{"saved":"","preferred_languages":["en"]}"#.withCString { capy_apple_prepare_launch($0, &languageError) }
        }
        precondition(languages != 0, "Header caption localization failed")
        capy_apple_launch_free(languages)
        let store = EditorStore(platform: 0, persistence: EditorPersistence(root: nil), managedWorkspaces: false, deferLaunch: true)
        store.headerLeadingInset = 0
        var stream = SnapshotStream()
        stream.restart()
        let launch = SnapshotDelivery(kind: .presentation, update: .ignored, generation: stream.generation,
            model: JSON(), paths: [], motion: nil,
            packet: JSON(["bootstrap": ["active_tag": "en"], "catalog": ["text_size_pt": 11, "canvas_bar_reappear_ms": 250]]))
        store.receive(.snapshot(launch), nil)
        let initial = try stream.receive(JSON([
            "namespace": 0,
            "state": [
                "revision": 1, "platform": "ipad", "fullscreen": false,
                "tabs": [["title": "Sketch", "width": 800, "height": 600]],
                "document_file": ["revision": 1, "epoch": 1, "close_ready": false],
                "camera": ["zoom": 1, "revision": 1], "commands": [], "requests": [], "notice": NSNull()
            ],
            "header": [
                "editing": false, "items": [], "components": [],
                "capy": ["icon": "capy", "enabled": true, "label": "Zen", "tooltip": ""],
                "sizes": [["id": "small", "height": 48, "tile": 36, "gap": 6, "item_gap": 6, "icon": 18, "capy_icon": 20]],
                "model": ["size": "small", "zones": [[], [["id": 1, "item": ["kind": "document_title"]]], []]]
            ],
            "layout": ["viewport": [1024, 768]],
            "application_menus": [],
            "document_tabs": ["selected": 1, "tabs": [["id": 1, "title": "Sketch"]],
                              "session_stamps": [["id": 1, "stamp": ["checkpoint": 1, "revision": 1]]]],
            "workspace_update": ["revision": 1, "model_revision": 1, "content_revision": 1, "drag": NSNull()]
        ]))
        store.receive(.snapshot(initial), nil)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1024, height: 60),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: EditorHeader(store: store).frame(width: 1024, height: 60))
        defer { window.contentView = nil; window.close() }
        func settle() async throws {
            for _ in 0..<8 {
                window.contentView?.layoutSubtreeIfNeeded()
                try await Task.sleep(for: .milliseconds(5))
            }
        }
        func measuredTitleWidth() throws -> Double? {
            guard !store.header.layoutKey.isEmpty else { return nil }
            let spec = try JSON.decode(store.header.layoutKey)
            return spec["request"]["metrics"].array.first { $0["id"].uint == 1 }?["width"].number
        }
        func waitLayout(_ label: String, until predicate: () throws -> Bool) async throws {
            let deadline = Date().addingTimeInterval(5)
            while !(try predicate()) {
                guard Date() < deadline else { throw NSError(domain: label, code: 1) }
                try await settle()
            }
            try await settle()
        }
        try await waitLayout("Header initial measurement") { try measuredTitleWidth() != nil }
        let initialKey = store.header.layoutKey
        let initialWidth = try measuredTitleWidth()!
        let steadyLift = try stream.receive(try JSON.decode(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],2],[["document_tabs","session_stamps","0","stamp","revision"],2],[["state","document_file","revision"],2],[["state","revision"],2]]}"#))
        store.receive(.snapshot(steadyLift), nil)
        try await settle()
        precondition(store.header.layoutKey == initialKey, "Steady stroke lift must not change header layout specification")
        let resize = try stream.receive(try JSON.decode(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],3],[["document_tabs","session_stamps","0","stamp","revision"],3],[["state","tabs","0","width"],4000],[["state","tabs","0","height"],3000],[["state","revision"],3]]}"#))
        store.receive(.snapshot(resize), nil)
        try await waitLayout("Header did not re-measure after tabs[0] size change") { store.header.layoutKey != initialKey }
        let resizedKey = store.header.layoutKey
        let resizedWidth = try measuredTitleWidth()!
        precondition(resizedWidth > initialWidth, "Single-drawing title slot must grow after resize (\(initialWidth) -> \(resizedWidth))")
        let undoResize = try stream.receive(try JSON.decode(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],4],[["document_tabs","session_stamps","0","stamp","revision"],4],[["state","tabs","0","width"],800],[["state","tabs","0","height"],600],[["state","revision"],4]]}"#))
        store.receive(.snapshot(undoResize), nil)
        try await waitLayout("Header did not re-measure after undo resize") { store.header.layoutKey != resizedKey }
        let undoneWidth = try measuredTitleWidth()
        precondition(undoneWidth == initialWidth)
        let redoResize = try stream.receive(try JSON.decode(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],5],[["document_tabs","session_stamps","0","stamp","revision"],5],[["state","tabs","0","width"],4000],[["state","tabs","0","height"],3000],[["state","revision"],5]]}"#))
        store.receive(.snapshot(redoResize), nil)
        try await waitLayout("Header did not re-measure after redo resize") { store.header.layoutKey == resizedKey }
        let redoneWidth = try measuredTitleWidth()
        precondition(redoneWidth == resizedWidth)
        let postResizeLift = try stream.receive(try JSON.decode(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],6],[["document_tabs","session_stamps","0","stamp","revision"],6],[["state","document_file","revision"],6],[["state","revision"],6]]}"#))
        store.receive(.snapshot(postResizeLift), nil)
        try await settle()
        precondition(store.header.layoutKey == resizedKey, "Steady stroke after resize must keep header layout quiet")
    }
}

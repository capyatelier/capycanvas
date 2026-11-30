import Foundation
import Observation
#if canImport(Combine)
import Combine
#endif

private func decoded(_ text: String) -> JSON { try! JSON.decode(text) }

@MainActor private final class Subscriber {
    var stream = SnapshotStream()
    let editor = EditorSnapshotState()
    private var namespace = 0
    init() { stream.restart() }
    @discardableResult func full(_ packet: JSON, namespace: Int? = nil, local: [String: Any] = [:]) -> SnapshotDelivery.Update {
        let named = namespace ?? self.namespace
        self.namespace = named
        return send(packet.replacing("namespace", with: JSON(named)), local: local)
    }
    @discardableResult func send(_ packet: String, local: [String: Any] = [:]) -> SnapshotDelivery.Update {
        send(decoded(packet), local: local)
    }
    @discardableResult func send(_ packet: JSON, local: [String: Any] = [:]) -> SnapshotDelivery.Update {
        editor.receive(try! stream.receive(packet, local: local))
    }
    func rejects(_ packet: String) -> Bool {
        do { _ = try stream.receive(JSON.decode(packet)); return false } catch { return true }
    }
}

private enum RustPackets {
    static let models = [
        #"{"application_menus":[{"enabled":false,"id":"edit"}],"color_preview":{"picker":{"preview":null}},"display_status":{"glass_regions":0,"panel_revision":null},"document_tabs":{"selected":1,"session_stamps":[{"id":1,"stamp":{"revision":1}}],"tabs":[{"id":1,"title":"Untitled"}]},"main_menu":{"extras":[]},"panels":[{"id":"layers","label":"Layers"}],"state":{"big":18446744073709551615,"camera":{"revision":1,"zoom":1},"command_search":null,"commands":[{"enabled":false,"id":"undo"},{"enabled":false,"id":"redo"}],"flag":true,"layers":[{"id":1,"name":"A","paint_revision":1},{"id":2,"name":"B","paint_revision":1}],"notice":null,"revision":1,"x/y":{"0":2,"a.b":1},"zero":-0.0},"workspace_update":{"canvas_bar":null,"content_revision":40,"drag":null,"model_revision":40,"revision":40}}"#,
        #"{"application_menus":[{"enabled":false,"id":"edit"}],"color_preview":{"picker":{"preview":null}},"display_status":{"glass_regions":0,"panel_revision":null},"document_tabs":{"selected":1,"session_stamps":[{"id":1,"stamp":{"revision":2}}],"tabs":[{"id":1,"title":"Untitled"}]},"main_menu":{"extras":[]},"panels":[{"id":"layers","label":"Layers"}],"state":{"big":18446744073709551615,"camera":{"revision":1,"zoom":1},"command_search":null,"commands":[{"enabled":true,"id":"undo"},{"enabled":false,"id":"redo"}],"flag":true,"layers":[{"id":1,"name":"A","paint_revision":2},{"id":2,"name":"B","paint_revision":1}],"notice":null,"revision":2,"x/y":{"0":2,"a.b":1},"zero":-0.0},"workspace_update":{"canvas_bar":null,"content_revision":40,"drag":null,"model_revision":40,"revision":40}}"#,
        #"{"application_menus":[{"enabled":false,"id":"edit"}],"color_preview":{"picker":{"preview":null}},"display_status":{"glass_regions":0,"panel_revision":null},"document_tabs":{"selected":1,"session_stamps":[{"id":1,"stamp":{"revision":2}}],"tabs":[{"id":1,"title":"Untitled"}]},"main_menu":{"extras":[]},"panels":[{"id":"layers","label":"Layers"}],"state":{"big":18446744073709551615,"camera":{"revision":1,"zoom":1},"command_search":null,"commands":[{"enabled":false,"id":"redo"},{"enabled":true,"id":"undo"}],"flag":1,"layers":[{"id":2,"name":"B","paint_revision":1},{"id":1,"name":"A","paint_revision":2}],"notice":{"id":5,"text":"Locked"},"revision":3,"x/y":{"0":2,"a.b":3},"zero":-0.0},"workspace_update":{"canvas_bar":null,"content_revision":41,"drag":null,"model_revision":41,"revision":41}}"#,
        #"{"application_menus":[{"enabled":false,"id":"edit"}],"color_preview":{"picker":{"preview":null}},"display_status":{"glass_regions":0,"panel_revision":null},"document_tabs":{"selected":1,"session_stamps":[{"id":1,"stamp":{"revision":2}}],"tabs":[{"id":1,"title":"Untitled"}]},"main_menu":{"extras":[]},"panels":[{"id":"layers","label":"Layers"}],"state":{"big":18446744073709551615,"camera":{"revision":1,"zoom":1},"command_search":null,"commands":[{"enabled":false,"id":"redo"},{"enabled":true,"id":"undo"}],"flag":1,"layers":[{"id":2,"name":"B","paint_revision":1}],"notice":null,"revision":4,"x/y":{"a.b":3},"zero":-0.0},"workspace_update":{"canvas_bar":null,"content_revision":42,"drag":null,"model_revision":42,"revision":42}}"#,
        #"{"application_menus":[{"enabled":false,"id":"edit"}],"color_preview":{"picker":{"preview":null}},"display_status":{"glass_regions":0,"panel_revision":null},"document_tabs":{"selected":1,"session_stamps":[{"id":1,"stamp":{"revision":2}}],"tabs":[{"id":1,"title":"Untitled"}]},"main_menu":{"extras":[]},"panels":[{"id":"layers","label":"Layers"}],"state":{"big":18446744073709551615,"camera":{"revision":1,"zoom":1},"command_search":null,"commands":[{"enabled":false,"id":"redo"},{"enabled":true,"id":"undo"}],"flag":1,"layers":[{"id":2,"name":"B","paint_revision":1}],"notice":null,"revision":4,"x/y":{"a.b":3},"zero":-0.0},"workspace_update":{"canvas_bar":null,"content_revision":42,"drag":null,"model_revision":42,"revision":42}}"#,
    ]
    static let updates = [
        #"{"model_update":[[["document_tabs","session_stamps","0","stamp","revision"],2],[["state","commands","0","enabled"],true],[["state","layers","0","paint_revision"],2],[["state","revision"],2]]}"#,
        #"{"model_update":[[["state","commands","0","enabled"],false],[["state","commands","0","id"],"redo"],[["state","commands","1","enabled"],true],[["state","commands","1","id"],"undo"],[["state","flag"],1],[["state","layers","0","id"],2],[["state","layers","0","name"],"B"],[["state","layers","0","paint_revision"],1],[["state","layers","1","id"],1],[["state","layers","1","name"],"A"],[["state","layers","1","paint_revision"],2],[["state","notice"],{"id":5,"text":"Locked"}],[["state","revision"],3],[["state","x/y","a.b"],3],[["workspace_update","content_revision"],41],[["workspace_update","model_revision"],41],[["workspace_update","revision"],41]]}"#,
        #"{"model_update":[[["state","layers"],[{"id":2,"name":"B","paint_revision":1}]],[["state","notice"],null],[["state","revision"],4],[["state","x/y"],{"a.b":3}],[["workspace_update","content_revision"],42],[["workspace_update","model_revision"],42],[["workspace_update","revision"],42]]}"#,
        #"{"model_update":[]}"#,
    ]
    static func full(_ index: Int, namespace: Int = 0) -> String { String(models[index].dropLast()) + #","namespace":\#(namespace)}"# }
}

@main struct SnapshotProjectionChecks {
    @MainActor static func main() throws {
        checkImmutableLookup()
        checkFirstReadAndPresenceTransitions()
        checkCompleteRestageAndStaleDeliveries()
        checkOverlayRollbackAndMalformedPackets()
        checkRustPackets()
        checkSteadyHatchingSequence()
        checkInitialActionsPublication()
        checkCanvasBarPublication()
        checkWorkspaceMotion()
        checkWorkspaceReflow()
        checkMixedDrawingTabsRefresh()
        checkOuterDeliveryAdmission()
        checkStationaryLayerDragRevalidation()
        #if canImport(SwiftUI)
        checkEditorStoreDeliveries()
        #endif
        try checkProjectionCore()
    }

    @MainActor private static func checkImmutableLookup() {
        let explicitNull = decoded(#"{"0":null,"nested":{"k":null}}"#).raw
        precondition(SnapshotStream.lookup(explicitNull, ["0"]) is NSNull)
        precondition(SnapshotStream.lookup(explicitNull, ["missing"]) == nil)
        precondition(SnapshotStream.lookup(explicitNull, ["nested", "k"]) is NSNull)
        precondition(SnapshotStream.lookup(explicitNull, ["nested", "absent"]) == nil)
        let dictOnly = decoded(#"{"a":1}"#).raw
        precondition(SnapshotStream.lookup(dictOnly, ["0"]) == nil)
        let arrayWithNull = decoded(#"[null,7]"#).raw
        precondition(SnapshotStream.lookup(arrayWithNull, ["0"]) is NSNull)
        precondition((SnapshotStream.lookup(arrayWithNull, ["1"]) as? NSNumber)?.intValue == 7)
        precondition(SnapshotStream.lookup(arrayWithNull, ["2"]) == nil)
        precondition(SnapshotStream.lookup(arrayWithNull, ["01"]) == nil)
        precondition(SnapshotStream.lookup(arrayWithNull, ["a"]) == nil)
        print("Immutable lookup checks passed: dictionary membership, explicit null and array boundaries")
    }

    @MainActor private static func checkFirstReadAndPresenceTransitions() {
        let wholeOnly = SnapshotProjection()
        wholeOnly.stage(JSON([String: Any]())).forEach { $0.publish() }
        let wholeAbsentToNull = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON(["optional": NSNull()]), candidates: ["optional"]).forEach { $0.publish() }
        precondition(wholeAbsentToNull.value == 1 && wholeOnly.unobserved.contains("optional") && wholeOnly["optional"].isNull)
        let wholeNullToValue = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON(["optional": 7]), candidates: ["optional"]).forEach { $0.publish() }
        precondition(wholeNullToValue.value == 1 && wholeOnly["optional"].uint == 7)
        let wholeValueToNull = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON(["optional": NSNull()]), candidates: ["optional"]).forEach { $0.publish() }
        precondition(wholeValueToNull.value == 1 && wholeOnly["optional"].isNull)
        let wholeNullToAbsent = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON([String: Any]()), candidates: ["optional"]).forEach { $0.publish() }
        precondition(wholeNullToAbsent.value == 1 && !wholeOnly.unobserved.contains("optional"))
        let wholeNoOp = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON([String: Any]()), candidates: ["optional"]).forEach { $0.publish() }
        precondition(wholeNoOp.value == 0)

        let subscriber = Subscriber(), editor = subscriber.editor
        let earlyNull = watch { _ = editor.state.isNull }
        let earlyMissing = watch { _ = editor.state["optional"].raw }
        let earlyPresentNull = watch { _ = editor.state["explicit"].raw }
        let earlyCommand = watch { _ = editor.command("undo")["enabled"].bool }
        let earlyWhole = watch { _ = editor.state.json }
        precondition(editor.state.isNull && editor.state["optional"].isNull && editor.command("undo").isNull)
        precondition(subscriber.full(JSON([
            "state": ["revision": 1, "explicit": NSNull(), "brush": ["size": 12], "commands": [["id": "undo", "enabled": true]]],
            "panels": [], "application_menus": []
        ])) == .full)
        precondition(earlyNull.value == 1 && earlyWhole.value == 1 && earlyPresentNull.value == 1 && earlyCommand.value == 1)
        precondition(earlyMissing.value == 0 && !editor.state.isNull && editor.command("undo")["enabled"].bool)

        let lateRead = watch { _ = editor.state["brush"]["size"].uint }
        precondition(editor.state["brush"]["size"].uint == 12)
        precondition(subscriber.send(#"{"model_update":[[["state","revision"],2]]}"#) == .update)
        precondition(lateRead.value == 0)
        precondition(subscriber.send(#"{"model_update":[[["state","brush","size"],24]]}"#) == .update)
        precondition(lateRead.value == 1 && editor.state["brush"]["size"].uint == 24)

        let fieldCycle = watch { _ = editor.state["optional"].raw }
        let wholeCycle = watch { _ = editor.state.json }
        precondition(subscriber.send(#"{"model_update":[[["state"],{"revision":2,"explicit":null,"optional":null,"brush":{"size":24},"commands":[{"id":"undo","enabled":true}]}]]}"#) == .update)
        precondition(fieldCycle.value == 1 && wholeCycle.value == 1 && editor.state.unobserved.contains("optional") && editor.state["optional"].isNull)
        let toValue = watch { _ = editor.state["optional"].raw }
        let wholeToValue = watch { _ = editor.state.json }
        precondition(subscriber.send(#"{"model_update":[[["state","optional"],42]]}"#) == .update)
        precondition(toValue.value == 1 && wholeToValue.value == 1 && editor.state["optional"].uint == 42)
        let toAbsent = watch { _ = editor.state["optional"].raw }
        let wholeToAbsent = watch { _ = editor.state.json }
        precondition(subscriber.send(#"{"model_update":[[["state"],{"revision":3,"explicit":null,"brush":{"size":24},"commands":[{"id":"undo","enabled":true}]}]]}"#) == .update)
        precondition(toAbsent.value == 1 && wholeToAbsent.value == 1 && !editor.state.unobserved.contains("optional"))
        print("First-read and presence transition checks passed: early/late reads and absent -> null -> value -> absent")
    }

    @MainActor private static func checkCompleteRestageAndStaleDeliveries() {
        let subscriber = Subscriber(), editor = subscriber.editor
        let launchBootstrap = SnapshotDelivery(kind: .presentation, update: .ignored, generation: 1, model: JSON(),
            paths: [], motion: nil, packet: JSON(["bootstrap": ["active_tag": "en"]]))
        precondition(editor.accepts(launchBootstrap))
        precondition(editor.receive(launchBootstrap) == .ignored)

        let staleBeforeFirst = SnapshotDelivery(kind: .complete, update: .full, generation: 0,
            model: JSON(["state": ["revision": 99]]), paths: [], motion: nil,
            packet: JSON(["bootstrap": ["active_tag": "fr"]]))
        precondition(!editor.accepts(staleBeforeFirst) && editor.receive(staleBeforeFirst) == .ignored)

        let firstComplete = try! subscriber.stream.receive(JSON([
            "namespace": 0,
            "state": ["revision": 1, "removable": "yes", "keep": 1,
                      "commands": [["id": "undo", "enabled": true], ["id": "temp", "enabled": true]]],
            "panels": [["id": "layers", "label": "Layers"], ["id": "old_panel", "label": "Old"]],
            "application_menus": [["id": "edit", "enabled": true], ["id": "old_menu", "enabled": true]],
            "workspace_update": ["revision": 10, "model_revision": 10, "content_revision": 10,
                                 "drag": ["group": ["id": 7, "bounds": ["x": 50]]]]
        ]))
        precondition(firstComplete.paths.isEmpty && editor.accepts(firstComplete))
        precondition(editor.receive(firstComplete) == .full)
        precondition(!editor.accepts(launchBootstrap))

        let removedField = watch { _ = editor.state["removable"].raw }
        let keptField = watch { _ = editor.state["keep"].uint }
        let removedCommand = watch { _ = editor.command("temp").raw }
        let removedPanel = watch { _ = editor.panel("old_panel").raw }
        let removedMenu = watch { _ = editor.applicationMenu("old_menu").raw }
        let removedDrag = watch { _ = editor.workspace.position(7).raw }
        let coherent = Changes()
        withObservationTracking({ _ = editor.state["removable"].raw }, onChange: {
            MainActor.assumeIsolated {
                if editor.state["removable"].isNull && editor.command("temp").isNull
                    && editor.panel("old_panel").isNull && editor.applicationMenu("old_menu").isNull
                    && editor.workspace.position(7).isNull { coherent.record() }
            }
        })
        let sameGenComplete = try! subscriber.stream.receive(JSON([
            "namespace": 0,
            "state": ["revision": 2, "keep": 1, "commands": [["id": "undo", "enabled": true]]],
            "panels": [["id": "layers", "label": "Layers"]],
            "application_menus": [["id": "edit", "enabled": true]],
            "workspace_update": ["revision": 11, "model_revision": 11, "content_revision": 11, "drag": NSNull()]
        ]))
        precondition(sameGenComplete.kind == .complete && sameGenComplete.paths.isEmpty && sameGenComplete.generation == firstComplete.generation)
        precondition(editor.receive(sameGenComplete) == .full)
        precondition(removedField.value == 1 && keptField.value == 0 && removedCommand.value == 1
            && removedPanel.value == 1 && removedMenu.value == 1 && removedDrag.value == 1 && coherent.value == 1)

        let gen1Update = try! subscriber.stream.receive(decoded(#"{"model_update":[[["state","revision"],3]]}"#))
        let newGenComplete = try! subscriber.stream.receive(JSON([
            "namespace": 1,
            "state": ["revision": 1, "keep": 2, "commands": []],
            "panels": [], "application_menus": [],
            "workspace_update": ["revision": 1, "model_revision": 1, "content_revision": 1, "drag": NSNull()]
        ]))
        precondition(newGenComplete.generation > firstComplete.generation && newGenComplete.paths.isEmpty)
        let undoRemoved = watch { _ = editor.command("undo").raw }
        let layersRemoved = watch { _ = editor.panel("layers").raw }
        let editRemoved = watch { _ = editor.applicationMenu("edit").raw }
        let keepUpdated = watch { _ = editor.state["keep"].uint }
        precondition(editor.receive(newGenComplete) == .full)
        precondition(undoRemoved.value == 1 && layersRemoved.value == 1 && editRemoved.value == 1 && keepUpdated.value == 1)
        precondition(editor.state["keep"].uint == 2 && editor.command("undo").isNull)

        let staleWatches = watch { _ = editor.state.json; _ = editor.snapshot.json }
        let staleBootstrap = SnapshotDelivery(kind: .complete, update: .full, generation: firstComplete.generation,
            model: firstComplete.model, paths: [], motion: nil, packet: JSON(["bootstrap": ["active_tag": "ja"]]))
        let prematureNewGenUpdate = SnapshotDelivery(kind: .update, update: .update, generation: newGenComplete.generation + 1,
            model: newGenComplete.model, paths: [["state", "keep"]], motion: nil, packet: JSON())
        for rejected in [firstComplete, sameGenComplete, gen1Update, staleBootstrap, prematureNewGenUpdate] {
            precondition(!editor.accepts(rejected))
            precondition(editor.receive(rejected) == .ignored)
        }
        precondition(staleWatches.value == 0 && editor.state["keep"].uint == 2 && editor.state["revision"].uint == 1)
        print("Complete restage and stale-delivery checks passed: same-gen/new-gen deletions, coherent publish and stale rejection")
    }

    @MainActor private static func checkOverlayRollbackAndMalformedPackets() {
        let subscriber = Subscriber(), editor = subscriber.editor
        precondition(subscriber.rejects(#"{"model_update":[[["state","revision"],2]]}"#))
        precondition(subscriber.full(JSON([
            "state": ["revision": 1, "camera": ["zoom": 1, "revision": 1], "brush": ["size": 10]],
            "workspace_update": ["revision": 10, "model_revision": 10, "content_revision": 10, "drag": NSNull()],
            "color_preview": ["picker": ["preview": NSNull()]],
            "display_status": ["glass_regions": 0],
            "document_tabs": ["selected": 1, "available": true]
        ])) == .full)

        for malformed in [
            #"{"state":{"revision":1},"model_update":[]}"#,
            #"{"state":{"revision":1}}"#,
            #"{"model_update":"bad"}"#,
            #"{"model_update":[[["state","missing"],1]]}"#,
            #"{"model_update":[[["state","revision"],1],[["state","revision"],2]]}"#,
            #"{"model_update":[[["state","revision","nested"],1]]}"#,
            #"{"namespace":99,"model_update":[]}"#
        ] {
            precondition(subscriber.rejects(malformed))
        }

        let camera = watch { _ = editor.state["camera"]["zoom"].uint }
        precondition(subscriber.send(JSON(["camera": ["zoom": 2, "revision": 2]])) == .camera)
        precondition(camera.value == 1 && editor.state["camera"]["zoom"].uint == 2)

        let rollback = watch { _ = editor.state["camera"]["zoom"].uint }
        let brush = watch { _ = editor.state["brush"]["size"].uint }
        precondition(subscriber.send(#"{"model_update":[]}"#) == .update)
        precondition(rollback.value == 1 && brush.value == 0 && editor.state["camera"]["zoom"].uint == 1)

        precondition(subscriber.send(JSON(["camera": ["zoom": 3, "revision": 3]])) == .camera)
        precondition(editor.state["camera"]["zoom"].uint == 3)
        let alreadyApplied = watch { _ = editor.state["camera"]["zoom"].uint }
        precondition(subscriber.send(#"{"model_update":[[["state","camera","zoom"],3],[["state","camera","revision"],3]]}"#) == .update)
        precondition(alreadyApplied.value == 0 && editor.state["camera"]["zoom"].uint == 3)

        let preview = watch { _ = editor.snapshot["color_preview"]["picker"]["preview"].raw }
        precondition(subscriber.send(JSON(["color_preview": ["picker": ["preview": [1, 0, 0, 1]]]])) == .presentation)
        precondition(preview.value == 1 && !editor.snapshot["color_preview"]["picker"]["preview"].isNull)
        let previewRollback = watch { _ = editor.snapshot["color_preview"]["picker"]["preview"].raw }
        precondition(subscriber.send(#"{"model_update":[[["state","revision"],2]]}"#) == .update)
        precondition(previewRollback.value == 1 && editor.snapshot["color_preview"]["picker"]["preview"].isNull)
        print("Overlay rollback and malformed packet checks passed")
    }

    @MainActor private static func checkRustPackets() {
        let subscriber = Subscriber(), editor = subscriber.editor
        precondition(subscriber.send(RustPackets.full(0)) == .full)
        precondition(editor.snapshot.json.stableKey == decoded(RustPackets.models[0]).stableKey)
        precondition(editor.state["big"].uint == UInt64.max && editor.state["zero"].number.sign == .minus && editor.state["flag"].bool)
        let undo = watch { _ = editor.command("undo")["enabled"].bool }
        let redo = watch { _ = editor.command("redo")["enabled"].bool }
        let menu = watch { _ = editor.applicationMenu("edit")["enabled"].bool }
        let coherent = Changes()
        withObservationTracking({ _ = editor.state["revision"].uint }, onChange: {
            MainActor.assumeIsolated {
                if editor.state["layers"][0]["paint_revision"].uint == 2 && editor.command("undo")["enabled"].bool
                    && editor.snapshot["document_tabs"]["session_stamps"][0]["stamp"]["revision"].uint == 2 { coherent.record() }
            }
        })
        precondition(subscriber.send(RustPackets.updates[0]) == .update)
        precondition(editor.snapshot.json.stableKey == decoded(RustPackets.models[1]).stableKey)
        precondition(undo.value == 1 && redo.value == 0 && menu.value == 0 && coherent.value == 1)

        let flag = watch { _ = editor.state["flag"].raw }
        let notice = watch { _ = editor.state["notice"].isNull }
        let movedUndo = watch { _ = editor.command("undo")["enabled"].bool }
        let movedRedo = watch { _ = editor.command("redo")["enabled"].bool }
        precondition(subscriber.send(RustPackets.updates[1]) == .update)
        precondition(editor.snapshot.json.stableKey == decoded(RustPackets.models[2]).stableKey)
        precondition(flag.value == 1 && editor.state["flag"].uint == 1)
        precondition(notice.value == 1 && movedUndo.value == 0 && movedRedo.value == 0)
        precondition(editor.command("undo")["enabled"].bool && !editor.command("redo")["enabled"].bool)

        let cleared = watch { _ = editor.state["notice"].isNull }
        precondition(subscriber.send(RustPackets.updates[2]) == .update)
        precondition(editor.snapshot.json.stableKey == decoded(RustPackets.models[3]).stableKey)
        precondition(cleared.value == 1 && !editor.state["x/y"].contains("0"))

        let quiet = watch { _ = editor.snapshot.json; _ = editor.state.json }
        precondition(subscriber.send(RustPackets.updates[3]) == .update && quiet.value == 0)
        print("Rust reducer packet replay checks passed")
    }

    @MainActor private static func checkSteadyHatchingSequence() {
        let subscriber = Subscriber(), editor = subscriber.editor
        precondition(subscriber.full(JSON([
            "state": [
                "revision": 100,
                "document_file": ["revision": 10, "epoch": 1, "modified": true, "close_ready": false],
                "layers": [["id": 1, "name": "Ink", "paint_revision": 10, "mask_revision": 0], ["id": 2, "name": "Paper", "paint_revision": 1, "mask_revision": 0]],
                "layer_tools": ["editing_layer": ["id": 1, "mask_selected": false, "paint_revision": 10], "tool": "brush",
                                "mask_editing": NSNull(), "canvas_size": NSNull()],
                "layer_properties": ["epoch": 3, "controls": [["id": "opacity"]]],
                "commands": [["id": "undo", "enabled": true], ["id": "redo", "enabled": false]],
                "brush": ["preset": 2, "size": 14],
                "camera": ["zoom": 1, "revision": 4],
                "tool_settings": [["id": "flow", "value": 1]],
                "colors": ["primary": [0, 0, 0, 1]],
                "workspace": ["zen_mode": false],
                "tabs": [["title": "Sketch", "width": 2731, "height": 2048]],
                "notice": NSNull(),
                "requests": []
            ],
            "panels": [["id": "layers", "label": "Layers"], ["id": "color", "label": "Color"]],
            "application_menus": [["id": "edit", "enabled": true]],
            "layout": ["viewport": [1366, 1024], "groups": [["id": 7]]],
            "header": ["editing": false],
            "color_panel": ["hdr": false],
            "proof_panel": ["mode": "off"],
            "bubbles": [],
            "main_menu": ["extras": []],
            "display_status": ["glass_regions": 4, "panel_revision": 2],
            "document_tabs": ["selected": 1, "available": true, "tabs": [["id": 1, "title": "Sketch"]],
                              "session_stamps": [["id": 1, "stamp": ["checkpoint": 10, "revision": 10]]]],
            "workspace_update": ["revision": 50, "model_revision": 50, "content_revision": 50, "drag": NSNull(), "canvas_bar": NSNull()]
        ])) == .full)

        let unchanged = watch {
            _ = editor.command("undo").raw
            _ = editor.command("redo").raw
            _ = editor.panel("layers").raw
            _ = editor.panel("color").raw
            _ = editor.applicationMenu("edit").raw
            _ = editor.snapshot["layout"].raw
            _ = editor.snapshot["header"].raw
            _ = editor.snapshot["color_panel"].raw
            _ = editor.snapshot["proof_panel"].raw
            _ = editor.snapshot["bubbles"].raw
            _ = editor.snapshot["main_menu"].raw
            _ = editor.snapshot["display_status"].raw
            _ = editor.documentTabs["tabs"].array.count
            _ = editor.documentTabs["selected"].uint
            _ = editor.documentFile["epoch"].uint
            _ = editor.layerTools["tool"].string
            _ = editor.layerTools["mask_editing"].raw
            _ = editor.layerTools["canvas_size"].raw
            _ = editor.editingLayer["id"].uint
            _ = editor.editingLayer["mask_selected"].bool
            _ = editor.layerRows.count
            _ = LayerRowInputs.read(layers: editor.layerRows, state: editor.state, swiped: nil, dragging: false)
            _ = editor.state["layer_properties"].raw
            _ = editor.state["brush"].raw
            _ = editor.state["camera"].raw
            _ = editor.state["tool_settings"].raw
            _ = editor.state["colors"].raw
            _ = editor.state["workspace"].raw
            _ = editor.state["tabs"].raw
            _ = editor.state["notice"].raw
            _ = editor.state["requests"].raw
            _ = editor.workspace.position(7).raw
            _ = editor.workspace.tab.raw
        }

        for stroke in 1...10 {
            let rev = 100 + stroke, doc = 10 + stroke, ws = 50 + stroke
            let lift = #"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],\#(doc)],[["document_tabs","session_stamps","0","stamp","revision"],\#(doc)],[["state","document_file","revision"],\#(doc)],[["state","layer_tools","editing_layer","paint_revision"],\#(doc)],[["state","layers","0","paint_revision"],\#(doc)],[["state","revision"],\#(rev)],[["workspace_update","content_revision"],\#(ws)],[["workspace_update","model_revision"],\#(ws)],[["workspace_update","revision"],\#(ws)]]}"#
            let layersChanged = watch { _ = editor.state["layers"][0]["paint_revision"].uint }
            let tabsChanged = watch { _ = editor.snapshot["document_tabs"]["session_stamps"][0]["stamp"]["revision"].uint }
            precondition(subscriber.send(lift) == .update)
            precondition(layersChanged.value == 1 && tabsChanged.value == 1)
            precondition(editor.state["layers"][0]["paint_revision"].uint == UInt64(doc))
            precondition(editor.snapshot["document_tabs"]["session_stamps"][0]["stamp"]["revision"].uint == UInt64(doc))
        }
        precondition(unchanged.value == 0, "Steady hatching lifts must not re-evaluate unchanged views")

        let maskQuiet = watch { _ = editor.layerRows }
        precondition(subscriber.send(#"{"model_update":[[["state","layers","0","mask_revision"],1]]}"#) == .update)
        precondition(maskQuiet.value == 0, "Mask revision updates must not wake layerRows")

        let undoChange = watch { _ = editor.command("undo")["enabled"].bool }
        let propsChange = watch { _ = editor.state["layer_properties"]["epoch"].uint }
        let brushChange = watch { _ = editor.state["brush"]["size"].uint }
        let tabsCountChange = watch { _ = editor.documentTabs["tabs"].array.count }
        let tabsSelectedChange = watch { _ = editor.documentTabs["selected"].uint }
        let epochChange = watch { _ = editor.documentFile["epoch"].uint }
        let modifiedChange = watch { _ = editor.documentFile["modified"].bool }
        let toolChange = watch { _ = editor.layerTools["tool"].string }
        let canvasSizeChange = watch { _ = editor.layerTools["canvas_size"].raw }
        let editingIDChange = watch { _ = editor.editingLayer["id"].uint }
        let editingMaskChange = watch { _ = editor.editingLayer["mask_selected"].bool }
        let layerRowsChange = watch { _ = editor.layerRows }
        precondition(subscriber.send(#"{"model_update":[[["state","commands","0","enabled"],false],[["state","layer_properties","epoch"],4],[["state","brush","size"],20],[["document_tabs","tabs"],[{"id":1,"title":"Sketch"},{"id":2,"title":"Study"}]],[["state","document_file","epoch"],2],[["state","layer_tools","tool"],"pick_visible"],[["state","layer_tools","editing_layer","id"],2],[["state","layers","0","name"],"Linework"]]}"#) == .update)
        precondition(undoChange.value == 1 && propsChange.value == 1 && brushChange.value == 1
            && tabsCountChange.value == 1 && tabsSelectedChange.value == 0
            && epochChange.value == 1 && modifiedChange.value == 0
            && toolChange.value == 1 && canvasSizeChange.value == 0
            && editingIDChange.value == 1 && editingMaskChange.value == 0
            && layerRowsChange.value == 1 && editor.layerRows[0]["name"].string == "Linework"
            && editor.documentTabs["tabs"].array.count == 2 && editor.documentFile["epoch"].uint == 2
            && editor.layerTools["tool"].string == "pick_visible" && editor.editingLayer["id"].uint == 2)

        let clearEditingNull = watch { _ = editor.editingLayer.isNull }
        let clearEditingID = watch { _ = editor.editingLayer["id"].uint }
        let keepTool = watch { _ = editor.layerTools["tool"].string }
        precondition(subscriber.send(#"{"model_update":[[["state","layer_tools","editing_layer"],null]]}"#) == .update)
        precondition(clearEditingNull.value == 1 && clearEditingID.value == 1 && keepTool.value == 0 && editor.editingLayer.isNull)

        let tabCountOverlay = watch { _ = editor.documentTabs["tabs"].array.count }
        let tabErrorOverlay = watch { _ = editor.documentTabs["storage_error"].raw }
        precondition(subscriber.send(JSON([
            "document_tabs": ["selected": 1, "available": true, "storage_error": "full",
                              "tabs": [["id": 1, "title": "Sketch"], ["id": 2, "title": "Study"]],
                              "session_stamps": [["id": 1, "stamp": ["checkpoint": 99, "revision": 99]]]]
        ])) == .presentation)
        precondition(tabCountOverlay.value == 0 && tabErrorOverlay.value == 1
            && editor.documentTabs["storage_error"].string == "full")
        let tabErrorRollback = watch { _ = editor.documentTabs["storage_error"].raw }
        precondition(subscriber.send(#"{"model_update":[[["state","revision"],120]]}"#) == .update)
        precondition(tabCountOverlay.value == 0 && tabErrorRollback.value == 1
            && editor.documentTabs["storage_error"].isNull)

        let completeLayerQuiet = watch { _ = editor.layerRows }
        var restaged = editor.snapshot.unobserved
        var restagedState = restaged["state"].object
        var restagedLayers = editor.state.unobserved["layers"].array.map(\.object)
        restagedLayers[0]["paint_revision"] = 999
        restagedState["layers"] = restagedLayers
        restaged = restaged.replacing("state", with: JSON(restagedState))
        precondition(subscriber.full(restaged) == .full)
        precondition(completeLayerQuiet.value == 0 && editor.state.unobserved["layers"][0]["paint_revision"].uint == 999)
        let completeLayerDrop = watch { _ = editor.layerRows }
        restagedState["layers"] = [restagedLayers[0]]
        precondition(subscriber.full(restaged.replacing("state", with: JSON(restagedState))) == .full)
        precondition(completeLayerDrop.value == 1 && editor.layerRows.count == 1)
        print("A10X steady hatching sequence passed: 10 lifts left all unchanged view inputs quiet")
    }

    @MainActor private static func checkProjectionCore() throws {
        let model = SnapshotProjection()
        func update(_ raw: Any) { model.stage(JSON(raw)).forEach { $0.publish() } }
        let initial = watch { _ = model.isNull }
        let missing = watch { _ = model["brush"]["size"].number }
        update(["brush": ["size": 24], "history": 0])
        precondition(initial.value == 1 && missing.value == 1)
        let retained = model.json
        let brush = watch { _ = model["brush"]["size"].number }
        let history = watch { _ = model["history"].uint }
        let nullness = watch { _ = model.isNull }
        let whole = watch { _ = model.json.raw }
        update(["brush": ["size": 24], "history": 1])
        precondition(brush.value == 0 && history.value == 1 && nullness.value == 0 && whole.value == 1)
        update(["brush": ["size": 48], "history": 1])
        precondition(brush.value == 1 && model["brush"]["size"].number == 48)
        precondition(retained["brush"]["size"].number == 24 && retained["history"].uint == 0)
        let unchanged = watch { _ = model.json.raw }
        let decoded = try JSON.decode(model.json.encoded())
        model.stage(decoded).forEach { $0.publish() }
        precondition(unchanged.value == 0)
        let removed = watch { _ = model["brush"].isNull }
        update(["history": 1])
        precondition(removed.value == 1 && nullness.value == 0)
        let restored = watch { _ = model["brush"].isNull }
        update(["brush": NSNull(), "history": 1])
        precondition(restored.value == 1)
        update(NSNull())
        precondition(nullness.value == 1 && model.isNull)

        let commands = SnapshotProjection()
        func commandUpdate(_ values: [[String: Any]]) {
            commands.stage(SnapshotProjection.indexed(JSON(values))).forEach { $0.publish() }
        }
        commandUpdate([["id": "undo", "enabled": false], ["id": "redo", "enabled": true]])
        let undo = watch { _ = commands["undo"]["enabled"].bool }
        let redo = watch { _ = commands["redo"]["enabled"].bool }
        commandUpdate([["id": "redo", "enabled": true], ["id": "undo", "enabled": true]])
        precondition(undo.value == 1 && redo.value == 0)
        commandUpdate([["id": "undo", "enabled": true], ["id": "redo", "enabled": true], ["id": "redo", "enabled": false]])
        precondition(redo.value == 0 && commands["redo"]["enabled"].bool)
        commandUpdate([["id": "undo", "enabled": true]])
        precondition(redo.value == 1 && commands["redo"].isNull)

        let posix = Locale(identifier: "en_US_POSIX")
        func decimal(_ text: String) -> NSDecimalNumber { NSDecimalNumber(string: text, locale: posix) }
        var unequalNumeric: [(Any, Any)] = [
            (true, 1), (UInt64.max, UInt64.max - 1),
            (0.0, -0.0), (0, -0.0), (-0.0, 0), (1.0, Double(1).nextUp), ([1, 2], [2, 1]), (NSNull(), false),
            (Int64(9007199254740993), 9007199254740992.0), (9007199254740992.0, Int64(9007199254740993)),
            (try JSON.decode("9007199254740993").raw, try JSON.decode("9007199254740992.0").raw),
            (try JSON.decode("9007199254740992.0").raw, try JSON.decode("9007199254740993").raw),
            (Int64(-9007199254740993), -9007199254740992.0), (-9007199254740992.0, Int64(-9007199254740993)),
            (try JSON.decode("-9007199254740993").raw, try JSON.decode("-9007199254740992.0").raw),
            (try JSON.decode("-9007199254740992.0").raw, try JSON.decode("-9007199254740993").raw),
            (UInt64.max, 18446744073709551616.0), (18446744073709551616.0, UInt64.max),
            (Int64.min + 1, Double(Int64.min)), (Double(Int64.min), Int64.min + 1),
            (try JSON.decode("-9223372036854775807").raw, try JSON.decode("-9223372036854775808").raw),
            (try JSON.decode("-9223372036854775808").raw, try JSON.decode("-9223372036854775807").raw),
            (try JSON.decode("0.012").raw, try JSON.decode("0.011999999999999999").raw),
            (try JSON.decode("0.011999999999999999").raw, try JSON.decode("0.012").raw),
            (NSNumber(value: 0.012), decimal("0.011999999999999999")),
            (decimal("0.011999999999999999"), NSNumber(value: 0.012)),
            (decimal("20000000000000000001"), NSNumber(value: 2e19)),
            (NSNumber(value: 2e19), decimal("20000000000000000001")),
            (decimal("-9223372036854776000"), Double(Int64.min)),
            (Double(Int64.min), decimal("-9223372036854776000")),
            (decimal("18446744073709552000"), Double(UInt64.max)),
            (Double(UInt64.max), decimal("18446744073709552000"))
        ]
        #if os(Linux)
        unequalNumeric += [
            (try JSON.decode("20000000000000000001").raw, try JSON.decode("2e19").raw),
            (try JSON.decode("2e19").raw, try JSON.decode("20000000000000000001").raw)
        ]
        #endif
        for (before, after) in unequalNumeric {
            update(["value": before])
            let changes = watch { _ = model["value"].raw }
            update(["value": after])
            precondition(changes.value == 1, "Expected numeric inequality for \(before) -> \(after)")
        }
        for (before, after): (Any, Any) in [
            (Int64(9007199254740992), 9007199254740992.0), (9007199254740992.0, Int64(9007199254740992)),
            (try JSON.decode("9007199254740992").raw, try JSON.decode("9007199254740992.0").raw),
            (try JSON.decode("9007199254740992.0").raw, try JSON.decode("9007199254740992").raw),
            (try JSON.decode("0.50000000000000000000").raw, try JSON.decode("0.5").raw),
            (try JSON.decode("0.5").raw, try JSON.decode("0.50000000000000000000").raw),
            (decimal("0.50000000000000000000"), NSNumber(value: 0.5)),
            (NSNumber(value: 0.5), decimal("0.50000000000000000000")),
            (decimal("20000000000000000000"), NSNumber(value: 2e19)),
            (NSNumber(value: 2e19), decimal("20000000000000000000")),
            (Int64.min, Double(Int64.min)), (Double(Int64.min), Int64.min),
            (0, 0.0), (0.0, 0)
        ] {
            update(["value": before])
            let changes = watch { _ = model["value"].raw }
            update(["value": after])
            precondition(changes.value == 0, "Expected numeric equality for \(before) -> \(after)")
        }
        print("Snapshot observation checks passed: fields, whole reads, presence, indexes and numeric fidelity")
    }

    @MainActor private static func checkWorkspaceMotion() {
        let subscriber = Subscriber(), editor = subscriber.editor
        func update(_ revision: Int, model: Int = 10, x: Int = 100, dragging: Bool = true) -> JSON {
            let bounds: [String: Any] = ["x": x, "y": 50, "width": 200, "height": 300]
            let drag: Any = dragging ? ["group": ["id": 7, "bounds": bounds],
                "tab": ["group": 7, "panel": "brushes", "preview": ["bounds": bounds]],
                "drop_hint": ["bounds": bounds]] : NSNull()
            return JSON(["revision": revision, "model_revision": model, "drag": drag])
        }
        func full(_ motion: JSON) -> JSON {
            JSON(["state": ["revision": motion["revision"].raw, "camera": ["zoom": 1],
                            "commands": [["id": "undo", "enabled": true]]],
                  "panels": [["id": "brushes", "label": "Brushes"]],
                  "application_menus": [["id": "edit", "enabled": true]],
                  "layout": ["groups": [["id": 7]]], "workspace_update": motion.raw])
        }
        precondition(subscriber.send(JSON(["workspace_update": update(11).raw])) == .ignored)
        precondition(subscriber.full(full(update(10))) == .full)
        let retained = editor.snapshot.json
        let models = watch {
            _ = editor.state["revision"].raw; _ = editor.snapshot["layout"].raw
            _ = editor.command("undo").raw; _ = editor.panel("brushes").raw; _ = editor.applicationMenu("edit").raw
        }
        let otherGroup = watch { _ = editor.workspace.position(8).raw }
        let moved = watch { _ = editor.workspace.position(7).raw }
        let tab = watch { _ = editor.workspace.tab.raw }
        let identity = watch { _ = editor.workspace.tabIdentity.raw }
        let camera = watch { _ = editor.state["camera"].raw }
        precondition(subscriber.send(JSON(["workspace_update": update(11, x: 120).raw])) == .workspace)
        precondition(moved.value == 1 && tab.value == 1 && identity.value == 0 && otherGroup.value == 0)
        precondition(camera.value == 0 && models.value == 0 && editor.state["revision"].uint == 10)
        precondition(editor.workspace.position(7)["x"].uint == 120 && retained["workspace_update"]["revision"].uint == 10)
        precondition(subscriber.send(JSON(["workspace_update": update(12, x: 130).raw, "camera": ["zoom": 2]])) == .workspace)
        precondition(camera.value == 1 && models.value == 0 && editor.state["revision"].uint == 10)
        precondition(editor.snapshot["state"]["camera"]["zoom"].uint == 2 && editor.workspace.revision == 12)
        precondition(subscriber.send(JSON(["camera": ["zoom": 3], "revision": 12])) == .camera)
        precondition(editor.state["revision"].uint == 10 && models.value == 0 && editor.workspace.revision == 12)
        let beforeRejected = editor.snapshot.json.stableKey
        let rejected = watch { _ = editor.workspace.position(7).raw; _ = editor.state["camera"].raw }
        for invalid in [update(11, x: 0), update(13, model: 9), update(13, model: 11)] {
            precondition(subscriber.send(JSON(["workspace_update": invalid.raw, "camera": ["zoom": 99]])) == .ignored)
        }
        precondition(subscriber.send(JSON(["workspace_update": ["revision": 13]])) == .ignored)
        precondition(rejected.value == 0 && editor.snapshot.json.stableKey == beforeRejected)
        let coherent = Changes()
        withObservationTracking({ _ = editor.workspace.position(7).raw }, onChange: {
            MainActor.assumeIsolated {
                if editor.state["revision"].uint == 13 && editor.workspace.modelRevision == 13
                    && editor.workspace.tab.isNull && editor.workspace.dropHint.isNull
                    && editor.workspace.position(7).isNull { coherent.record() }
            }
        })
        precondition(subscriber.full(full(update(13, model: 13, dragging: false))) == .full)
        precondition(coherent.value == 1 && identity.value == 1 && otherGroup.value == 0)
        print("Workspace observation checks passed")
    }

    @MainActor private static func checkWorkspaceReflow() {
        let subscriber = Subscriber(), editor = subscriber.editor
        func update(_ revision: Int, model: Int, content: Int) -> JSON {
            JSON(["revision": revision, "model_revision": model, "content_revision": content, "drag": NSNull()])
        }
        func packet(_ revision: Int = 11, model: Int = 11, content: Int = 10, width: Int = 350) -> JSON {
            let bounds = ["x": 0, "y": 48, "width": width, "height": 400]
            return JSON(["workspace_update": update(revision, model: model, content: content).raw,
                "layout": ["viewport": [1200, 900], "tab_bar_height": 36,
                    "work_area": bounds, "status": bounds, "groups": [["id": 7, "bounds": bounds]], "collapsed": [], "dividers": []],
                "workspace_layout": ["bands": [["id": 1, "extent": width]], "floating": [], "collapsed": [], "fit_tab_groups": [7], "fit_height_groups": [],
                    "column_stacks": [["column": 7, "members": [7], "drawers": false, "auto_hide": false]]],
                "header_presentation": ["height": 44, "items": [["id": 7, "bounds": bounds]]],
                "camera": ["zoom": 2, "revision": 1], "panel_measurements": [["panel": "brushes", "tab_widths": [90, 36], "content_height": 300]]])
        }
        func full(_ revision: Int, width: Int) -> JSON {
            let reflow = packet(revision, model: revision, content: revision, width: width)
            let dimensions = reflow["workspace_layout"].replacing("panels", with: JSON([["id": "brushes", "name": "Original definition"]]))
            return JSON(["state": ["revision": revision, "camera": ["zoom": 1, "revision": 1],
                "workspace": ["layout": dimensions.raw, "zen_mode": false],
                "commands": [["id": "undo", "enabled": true]]],
                "panels": [["id": "brushes", "title": "Brushes"]], "application_menus": [["id": "edit", "enabled": true]],
                "layout": reflow["layout"].raw, "header_presentation": reflow["header_presentation"].raw,
                "panel_measurements": [], "workspace_update": reflow["workspace_update"].raw])
        }
        precondition(subscriber.send(packet()) == .ignored)
        precondition(subscriber.full(full(10, width: 200)) == .full)
        let original = editor.snapshot.json
        let content = watch {
            _ = editor.state["revision"].raw; _ = editor.command("undo").raw
            _ = editor.panel("brushes").raw; _ = editor.applicationMenu("edit").raw
        }
        let coherent = Changes()
        withObservationTracking({ _ = editor.snapshot["layout"].raw }, onChange: {
            MainActor.assumeIsolated {
                if editor.workspace.modelRevision == 11 && editor.workspace.contentRevision == 10
                    && editor.state["revision"].uint == 10 && editor.state["camera"]["zoom"].uint == 2
                    && editor.state["workspace"]["layout"]["bands"][0]["extent"].uint == 350
                    && editor.state["workspace"]["layout"]["column_stacks"][0]["members"][0].uint == 7
                    && editor.state["workspace"]["layout"]["header_presentation"].isNull
                    && editor.snapshot["header_presentation"]["items"][0]["bounds"]["width"].uint == 350
                    && editor.snapshot["panel_measurements"][0]["content_height"].uint == 300 { coherent.record() }
            }
        })
        precondition(subscriber.send(packet()) == .reflow)
        precondition(coherent.value == 1 && content.value == 0)
        precondition(editor.snapshot["state"]["workspace"]["layout"]["panels"][0]["name"].string == "Original definition")
        precondition(original["state"]["workspace"]["layout"]["bands"][0]["extent"].uint == 200)
        let accepted = editor.snapshot.json.stableKey
        let malformed = [packet(12, model: 12, content: 9), packet(12, model: 9), packet(9, model: 9),
            packet(12, model: 12).replacing("camera", with: JSON()),
            packet(12, model: 12).replacing("panel_measurements", with: JSON()),
            packet(12, model: 12).replacing("header_presentation", with: JSON()),
            packet(12, model: 12).replacing("layout", with: JSON(["groups": []])),
            packet(12, model: 12).replacing("workspace_layout", with: JSON(["bands": []]))]
        for value in malformed { precondition(subscriber.send(value) == .ignored && editor.snapshot.json.stableKey == accepted) }
        precondition(subscriber.send(JSON(["workspace_update": update(12, model: 11, content: 9).raw])) == .ignored)
        precondition(subscriber.send(JSON(["workspace_update": update(12, model: 11, content: 10).raw])) == .workspace)
        precondition(editor.workspace.modelRevision == 11 && editor.workspace.contentRevision == 10 && content.value == 0)
        precondition(subscriber.full(full(13, width: 200)) == .full)
        precondition(editor.state["revision"].uint == 13 && editor.workspace.contentRevision == 13 && content.value == 1)
        let phoneFields: [String: Any] = ["phone_tools": [["id": "brush"]],
            "phone_settings": [["id": "size"]], "phone_sliders": [["value": 24]],
            "capy_caption": ["text": "Draw"]]
        func phonePacket(_ value: JSON, phone: Bool) -> JSON {
            var raw = value.object
            if phone {
                raw["layout"] = value["layout"].replacing("phone", with: JSON(["hidden": false])).raw
                for (key, field) in phoneFields { raw[key] = field }
            }
            return JSON(raw)
        }
        let phoneKeys = Array(phoneFields.keys)
        for (revision, phone) in [(14, true), (15, true), (16, false)] {
            let next = phonePacket(packet(revision, model: revision, content: 13, width: 350 + revision), phone: phone)
            let coherentPhone = Changes()
            withObservationTracking({ _ = editor.snapshot["layout"].raw }, onChange: {
                MainActor.assumeIsolated {
                    if phoneKeys.allSatisfy({ key in
                        editor.snapshot[key].stableKey == next[key].stableKey
                            && (editor.snapshot.json.object[key] != nil) == phone
                    }) { coherentPhone.record() }
                }
            })
            precondition(subscriber.send(next) == .reflow)
            precondition(coherentPhone.value == 1 && editor.state["revision"].uint == 13)
            let retainedPhone = editor.snapshot.json
            precondition(subscriber.send(JSON(["camera": ["zoom": revision]])) == .camera)
            for key in phoneFields.keys {
                precondition(editor.snapshot[key].stableKey == retainedPhone[key].stableKey)
                precondition((editor.snapshot.json.object[key] != nil) == phone)
            }
        }
        precondition(subscriber.full(phonePacket(full(17, width: 200), phone: true)) == .full)
        for (key, value) in phoneFields { precondition(editor.snapshot[key].stableKey == JSON(value).stableKey) }
        precondition(subscriber.full(full(18, width: 200)) == .full)
        precondition(phoneFields.keys.allSatisfy { editor.snapshot.json.object[$0] == nil })
        print("Workspace reflow checks passed")
    }

    @MainActor private static func checkInitialActionsPublication() {
        let subscriber = Subscriber(), editor = subscriber.editor
        precondition(subscriber.full(JSON(["state": ["revision": 4, "camera": ["zoom": 1]],
            "shaders_ready": true]), local: ["initial_actions_ready": false]) == .full)
        let retained = editor.snapshot.json
        let content = watch { _ = editor.state["revision"]; _ = editor.snapshot["shaders_ready"] }
        let camera = watch { _ = editor.state["camera"] }
        let ready = watch { _ = editor.snapshot["initial_actions_ready"] }
        precondition(subscriber.send(JSON([String: Any]()), local: ["initial_actions_ready": true]) == .presentation)
        precondition(ready.value == 1 && editor.snapshot["initial_actions_ready"].bool)
        precondition(content.value == 0 && camera.value == 0 && !retained["initial_actions_ready"].bool)
        let unchanged = watch { _ = editor.snapshot.json }
        precondition(subscriber.send(JSON([String: Any]()), local: ["initial_actions_ready": true]) == .ignored)
        precondition(unchanged.value == 0)
        let reset = watch { _ = editor.snapshot["initial_actions_ready"] }
        precondition(subscriber.send(JSON(["revision": 4, "camera": ["zoom": 2]]), local: ["initial_actions_ready": false]) == .camera)
        precondition(reset.value == 1 && !editor.snapshot["initial_actions_ready"].bool && camera.value == 1 && content.value == 0)
        precondition(subscriber.send(JSON(["revision": 4, "camera": ["zoom": 3]]), local: ["initial_actions_ready": false]) == .camera)
        precondition(!editor.snapshot["initial_actions_ready"].bool && editor.state["revision"].uint == 4)
        for (intVal, floatVal): (Any, Any) in [
            (decoded("9007199254740993").raw, decoded("9007199254740992.0").raw),
            (Int64(9007199254740993), 9007199254740992.0)
        ] {
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": intVal]) == .presentation)
            precondition(editor.snapshot["numeric_sideband"].uint == 9007199254740993)
            let toFloat = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": floatVal]) == .presentation,
                "Owner sideband must distinguish 9007199254740993 -> 9007199254740992.0")
            precondition(toFloat.value == 1 && editor.snapshot["numeric_sideband"].uint == 9007199254740992)
            let toInt = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": intVal]) == .presentation,
                "Owner sideband must distinguish 9007199254740992.0 -> 9007199254740993")
            precondition(toInt.value == 1 && editor.snapshot["numeric_sideband"].uint == 9007199254740993)
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": 0]) == .presentation)
        }
        precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": Int64(9007199254740992)]) == .presentation)
        precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": 9007199254740992.0]) == .ignored)
        let posix = Locale(identifier: "en_US_POSIX")
        func decimal(_ text: String) -> NSDecimalNumber { NSDecimalNumber(string: text, locale: posix) }
        var sidebandPairs: [(String, Any, Any)] = [
            ("decoded 0.012 <-> 0.011999999999999999", decoded("0.012").raw, decoded("0.011999999999999999").raw),
            ("decimal 0.012 <-> 0.011999999999999999", NSNumber(value: 0.012), decimal("0.011999999999999999")),
            ("decimal 20000000000000000001 <-> 2e19", decimal("20000000000000000001"), NSNumber(value: 2e19))
        ]
        #if os(Linux)
        sidebandPairs.append(("decoded 20000000000000000001 <-> 2e19", decoded("20000000000000000001").raw, decoded("2e19").raw))
        #endif
        for (label, first, second) in sidebandPairs {
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": first]) == .presentation)
            let forward = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": second]) == .presentation,
                "Owner sideband must distinguish forward \(label)")
            precondition(forward.value == 1
                && SnapshotProjection.equal(editor.snapshot["numeric_sideband"].raw, second)
                && !SnapshotProjection.equal(editor.snapshot["numeric_sideband"].raw, first))
            let backward = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": first]) == .presentation,
                "Owner sideband must distinguish reverse \(label)")
            precondition(backward.value == 1
                && SnapshotProjection.equal(editor.snapshot["numeric_sideband"].raw, first)
                && !SnapshotProjection.equal(editor.snapshot["numeric_sideband"].raw, second))
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": 0]) == .presentation)
        }
        for (halfDecimal, halfBinary): (Any, Any) in [
            (decoded("0.50000000000000000000").raw, decoded("0.5").raw),
            (decimal("0.50000000000000000000"), NSNumber(value: 0.5))
        ] {
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": halfDecimal]) == .presentation)
            let equalToBinary = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": halfBinary]) == .ignored && equalToBinary.value == 0)
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": 0]) == .presentation)
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": halfBinary]) == .presentation)
            let equalToDecimal = watch { _ = editor.snapshot["numeric_sideband"].raw }
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": halfDecimal]) == .ignored && equalToDecimal.value == 0)
            precondition(subscriber.send(JSON([String: Any]()), local: ["numeric_sideband": 0]) == .presentation)
        }
        print("Local sideband checks passed")
    }

    @MainActor private static func checkCanvasBarPublication() {
        let subscriber = Subscriber(), editor = subscriber.editor
        let context: [String: Any] = ["kind": "selection", "generation": 1]
        func presentation(_ hold: Int, x: Int?) -> Any {
            let layout: Any = x.map { ["items": 2, "bounds": ["x": $0, "y": 500, "width": 300, "height": 36]] } ?? NSNull()
            return ["context": context, "hold": hold, "layout": layout]
        }
        func update(_ revision: Int, _ value: Any) -> JSON {
            JSON(["revision": revision, "model_revision": 10, "content_revision": 10, "drag": NSNull(), "canvas_bar": value])
        }
        precondition(subscriber.full(JSON(["state": ["revision": 10, "camera": ["zoom": 1], "brush": ["size": 24]],
            "workspace_update": update(10, presentation(0, x: 100)).raw])) == .full)
        let content = watch { _ = editor.state["revision"].raw; _ = editor.state["brush"].raw }
        precondition(subscriber.send(JSON(["workspace_update": update(11, presentation(2, x: nil)).raw])) == .workspace)
        precondition(subscriber.send(JSON(["workspace_update": update(12, presentation(4, x: nil)).raw])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"].isNull && content.value == 0)
        let layout = watch { _ = editor.snapshot["workspace_update"]["canvas_bar"]["layout"].raw }
        precondition(subscriber.send(JSON(["workspace_update": update(13, presentation(4, x: 200)).raw, "camera": ["zoom": 2]])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"]["bounds"]["x"].uint == 200)
        precondition(layout.value == 1 && content.value == 0 && editor.state["camera"]["zoom"].uint == 2)
        precondition(subscriber.send(JSON(["camera": ["zoom": 3]])) == .camera)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"]["bounds"]["x"].uint == 200)
        precondition(subscriber.send(JSON(["workspace_update": update(12, NSNull()).raw])) == .ignored)
        precondition(subscriber.send(JSON(["workspace_update": update(14, NSNull()).raw])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"].isNull && content.value == 0)
        print("Canvas bar projection checks passed")
    }

    @MainActor private static func checkMixedDrawingTabsRefresh() {
        var stream = SnapshotStream()
        stream.restart()
        let editor = EditorSnapshotState()
        var tabView = JSON()
        var tabRefreshes = 0
        func deliver(_ packet: JSON) -> SnapshotDelivery.Update {
            let delivery = try! stream.receive(packet)
            let update = editor.receive(delivery)
            if update != .ignored && editor.refreshesDrawingTabs(delivery, update: update) {
                tabRefreshes += 1
                tabView = editor.snapshot["document_tabs"].replacing("session_stamps", with: JSON())
            }
            return update
        }
        let bounds: [String: Any] = ["x": 0, "y": 48, "width": 350, "height": 400]
        func tabs(_ error: Any) -> [String: Any] {
            ["selected": 1, "storage_error": error, "tabs": [["id": 1, "title": "Sketch"]], "session_stamps": []]
        }
        precondition(deliver(JSON([
            "namespace": 0,
            "state": ["revision": 1, "camera": ["zoom": 1, "revision": 1], "command_search": NSNull(),
                      "workspace": ["layout": ["bands": [], "floating": [], "collapsed": [],
                                               "fit_tab_groups": [], "fit_height_groups": [], "column_stacks": []]],
                      "commands": []],
            "panels": [], "application_menus": [],
            "layout": ["viewport": [1200, 900], "tab_bar_height": 36, "work_area": bounds, "status": bounds,
                       "groups": [["id": 7, "bounds": bounds]], "collapsed": [], "dividers": []],
            "header_presentation": ["height": 44, "items": []],
            "panel_measurements": [],
            "color_preview": ["picker": ["preview": NSNull()]],
            "document_tabs": tabs(NSNull()),
            "workspace_update": ["revision": 10, "model_revision": 10, "content_revision": 10, "drag": NSNull()]
        ])) == .full)
        precondition(tabRefreshes == 1 && tabView["storage_error"].isNull)

        precondition(deliver(JSON(["camera": ["zoom": 2, "revision": 2]])) == .camera)
        precondition(tabRefreshes == 1)

        precondition(deliver(JSON(["camera": ["zoom": 3, "revision": 3], "document_tabs": tabs("disk full")])) == .camera)
        precondition(tabRefreshes == 2 && tabView["storage_error"].string == "disk full",
            "Camera packet carrying document_tabs must refresh drawing tabs")

        precondition(deliver(JSON([
            "workspace_update": ["revision": 11, "model_revision": 10, "content_revision": 10, "drag": NSNull()],
            "document_tabs": tabs(NSNull())
        ])) == .workspace)
        precondition(tabRefreshes == 3 && tabView["storage_error"].isNull,
            "Workspace packet carrying document_tabs must clear visible tab error")

        precondition(deliver(JSON([
            "workspace_update": ["revision": 12, "model_revision": 12, "content_revision": 10, "drag": NSNull()],
            "layout": ["viewport": [1200, 900], "tab_bar_height": 36, "work_area": bounds, "status": bounds,
                       "groups": [["id": 7, "bounds": bounds]], "collapsed": [], "dividers": []],
            "workspace_layout": ["bands": [["id": 1, "extent": 350]], "floating": [], "collapsed": [],
                                 "fit_tab_groups": [], "fit_height_groups": [], "column_stacks": []],
            "header_presentation": ["height": 44, "items": []],
            "camera": ["zoom": 3, "revision": 3],
            "panel_measurements": [],
            "document_tabs": tabs("quota")
        ])) == .reflow)
        precondition(tabRefreshes == 4 && tabView["storage_error"].string == "quota",
            "Reflow packet carrying document_tabs must refresh drawing tabs")

        precondition(deliver(JSON(["command_search": ["open": true], "document_tabs": tabs(NSNull())])) == .search)
        precondition(tabRefreshes == 5 && tabView["storage_error"].isNull,
            "Search packet carrying document_tabs must clear visible tab error")

        precondition(deliver(JSON(["color_preview": ["picker": ["preview": [1, 0, 0, 1]]]])) == .presentation)
        precondition(tabRefreshes == 5)

        precondition(deliver(JSON(["document_tabs": tabs("offline")])) == .presentation)
        precondition(tabRefreshes == 6 && tabView["storage_error"].string == "offline")

        precondition(deliver(decoded(#"{"model_update":[[["state","revision"],2]]}"#)) == .update)
        precondition(tabRefreshes == 7 && tabView["storage_error"].isNull,
            "Model update must refresh drawing tabs and roll back sparse tab overlay")
        print("Mixed drawing-tab refresh checks passed: camera, workspace, reflow, search, presentation and model updates")
    }

    @MainActor private static func checkOuterDeliveryAdmission() {
        var stream = SnapshotStream()
        stream.restart()
        let editor = EditorSnapshotState()
        var wakes = 0, applied = 0, polls = 0, workspaceWakes = 0, persistenceUpdates = 0
        var failure: String?
        func send(_ delivery: NativeDelivery?, _ error: String? = nil) {
            editor.deliver(delivery, error: error,
                displayPoll: { polls += 1 },
                workspaceWake: { workspaceWakes += 1 },
                persistence: { _ in persistenceUpdates += 1 },
                recordError: { next in
                    let changed = failure != next
                    failure = next
                    return changed
                },
                applySnapshot: { next in
                    applied += 1
                    _ = editor.receive(next)
                },
                wake: { wakes += 1 })
        }

        let launchBootstrap = SnapshotDelivery(kind: .presentation, update: .ignored, generation: stream.generation,
            model: JSON(), paths: [], motion: nil, packet: JSON(["bootstrap": ["active_tag": "en"]]))
        send(.snapshot(launchBootstrap))
        precondition(applied == 1 && wakes == 1, "Accepted sparse launch bootstrap must wake")

        send(nil, nil)
        precondition(wakes == 2 && applied == 1, "Independent native wake must wake")

        send(.displayPoll)
        send(.workspaceWake)
        send(.persistence(JSON(["pending": 0])))
        precondition(polls == 1 && workspaceWakes == 1 && persistenceUpdates == 1 && wakes == 2)

        let completeGen1 = try! stream.receive(JSON([
            "namespace": 0, "state": ["revision": 1], "panels": [], "application_menus": []
        ]))
        send(.snapshot(completeGen1))
        precondition(applied == 2 && wakes == 3)

        let completeGen2 = try! stream.receive(JSON([
            "namespace": 1, "state": ["revision": 1], "panels": [], "application_menus": []
        ]))
        precondition(completeGen2.generation > completeGen1.generation)
        send(.snapshot(completeGen2))
        precondition(applied == 3 && wakes == 4)

        let retiredUpdate = SnapshotDelivery(kind: .update, update: .update, generation: completeGen1.generation,
            model: completeGen1.model, paths: [["state", "revision"]], motion: nil, packet: JSON())
        let prematureUpdate = SnapshotDelivery(kind: .update, update: .update, generation: completeGen2.generation + 1,
            model: completeGen2.model, paths: [["state", "revision"]], motion: nil, packet: JSON())
        for retired in [completeGen1, launchBootstrap, retiredUpdate, prematureUpdate] {
            send(.snapshot(retired), nil)
            precondition(applied == 3 && wakes == 4 && failure == nil,
                "Retired or premature snapshot must produce zero wakes through outer entry")
            send(.snapshot(retired), "stale error")
            precondition(applied == 3 && wakes == 4 && failure == nil,
                "Retired or premature snapshot must be rejected before handling accompanying errors")
        }

        send(nil, "independent error")
        precondition(failure == "independent error" && wakes == 5)
        send(nil, "independent error")
        precondition(wakes == 5)
        send(nil, nil)
        precondition(wakes == 6)
        print("Outer delivery admission checks passed: zero wakes/errors on retired snapshots, sparse bootstrap and native wakes preserved")
    }

    @MainActor private static func checkStationaryLayerDragRevalidation() {
        let subscriber = Subscriber(), editor = subscriber.editor
        func layerRow(_ id: UInt64, selected: Bool) -> [String: Any] {
            ["id": id, "selected": selected, "can_drop_below": true, "drag_from_handle": true,
             "drag_from_body": ["mouse"], "swipe_actions": [], "right_swipe": NSNull()]
        }
        precondition(subscriber.full(JSON([
            "state": ["revision": 10, "document_file": ["epoch": 1],
                      "layers": [layerRow(1, selected: true), layerRow(2, selected: false)]]
        ])) == .full)

        var idleInputs = LayerRowInputs(rows: [], dragRevision: nil)
        let idleWatch = watch { idleInputs = LayerRowInputs.read(layers: editor.layerRows, state: editor.state, swiped: nil, dragging: false) }
        precondition(idleInputs.dragRevision == nil)
        precondition(subscriber.send(#"{"model_update":[[["state","revision"],11]]}"#) == .update)
        precondition(idleWatch.value == 0, "Idle layer row inputs must not observe state.revision")

        let hitGroup = LayerDropHit(target: 2, fraction: 0.5, surface: "row")
        var preview = LayerDropPreview(id: 1, revision: 11)
        let firstRequest = preview.prepare(hit: hitGroup, revision: 11, refresh: false)!
        var dragInputsBefore = LayerRowInputs(rows: [], dragRevision: nil)
        let dragWatch = watch { dragInputsBefore = LayerRowInputs.read(layers: editor.layerRows, state: editor.state, swiped: nil, dragging: true) }
        precondition(preview.apply(JSON(["epoch": 1, "target": 2, "position": "into"]),
            request: firstRequest, expectedEpoch: 1, currentEpoch: 1,
            expectedRevision: 11, currentRevision: 11, layers: editor.state["layers"].array))
        precondition(preview.target == 2 && preview.position == "into")
        precondition(!preview.needsRevalidation(currentRevision: 11, currentHit: hitGroup))

        precondition(subscriber.send(#"{"model_update":[[["state","layers","1","selected"],true],[["state","revision"],12]]}"#) == .update)
        let dragInputsAfter = LayerRowInputs.read(layers: editor.layerRows, state: editor.state, swiped: nil, dragging: true)
        precondition(dragWatch.value == 1 && dragInputsAfter != dragInputsBefore,
            "Adding the destination group to selection must invalidate active drag inputs")
        precondition(preview.needsRevalidation(currentRevision: 12, currentHit: hitGroup),
            "Stationary drag must revalidate when selection changes")

        let secondRequest = preview.prepare(hit: hitGroup, revision: 12, refresh: true)!
        precondition(preview.target == nil && preview.position == nil && secondRequest != firstRequest)
        precondition(!preview.apply(JSON(["epoch": 1, "target": 2, "position": "into"]),
            request: firstRequest, expectedEpoch: 1, currentEpoch: 1,
            expectedRevision: 11, currentRevision: 12, layers: editor.state["layers"].array),
            "Late reply for superseded request must be rejected")
        precondition(preview.apply(JSON(["epoch": 1, "target": NSNull(), "position": NSNull()]),
            request: secondRequest, expectedEpoch: 1, currentEpoch: 1,
            expectedRevision: 12, currentRevision: 12, layers: editor.state["layers"].array))
        precondition(preview.target == nil && preview.position == nil)

        var racePreview = LayerDropPreview(id: 1, revision: 12)
        let raceRequest = racePreview.prepare(hit: hitGroup, revision: 12, refresh: false)!
        precondition(subscriber.send(#"{"model_update":[[["state","layers","1","selected"],false],[["state","revision"],13]]}"#) == .update)
        precondition(!racePreview.apply(JSON(["epoch": 1, "target": 2, "position": "into"]),
            request: raceRequest, expectedEpoch: 1, currentEpoch: 1,
            expectedRevision: 12, currentRevision: 13, layers: editor.state["layers"].array),
            "Late reply arriving after revision adoption before validation must be rejected")
        precondition(racePreview.target == nil && racePreview.position == nil)
        print("Stationary layer drag checks passed: idle revision-free, selection invalidation clears marker and rejects late replies")
    }

    #if canImport(SwiftUI)
    @MainActor private static func checkEditorStoreDeliveries() {
        var languageError: UInt64 = 0
        let languages = DispatchQueue.global().sync {
            #"{"saved":"","preferred_languages":["en"]}"#.withCString { capy_apple_prepare_launch($0, &languageError) }
        }
        precondition(languages != 0, "Header caption localization failed")
        capy_apple_launch_free(languages)
        var stream = SnapshotStream()
        stream.restart()
        let store = EditorStore(platform: 0, persistence: EditorPersistence(root: nil), managedWorkspaces: false, deferLaunch: true)
        var wakes = 0
        store.wake = { wakes += 1 }

        let launchBootstrap = SnapshotDelivery(kind: .presentation, update: .ignored, generation: stream.generation,
            model: JSON(), paths: [], motion: nil,
            packet: JSON(["bootstrap": ["active_tag": "en"], "catalog": ["canvas_bar_reappear_ms": 250]]))
        store.receive(.snapshot(launchBootstrap), nil)
        precondition(wakes == 1 && store.interfaceLanguage == "en")

        store.receive(nil, nil)
        precondition(wakes == 2)

        let bounds: [String: Any] = ["x": 0, "y": 48, "width": 350, "height": 400]
        func tabs(_ error: Any) -> [String: Any] {
            ["selected": 1, "storage_error": error, "tabs": [["id": 1, "title": "Sketch"]], "session_stamps": []]
        }
        let completeGen1 = try! stream.receive(JSON([
            "namespace": 0,
            "state": ["revision": 1, "camera": ["zoom": 1, "revision": 1], "command_search": NSNull(),
                      "tabs": [["title": "Sketch", "width": 100, "height": 100]],
                      "workspace": ["layout": ["bands": [], "floating": [], "collapsed": [],
                                               "fit_tab_groups": [], "fit_height_groups": [], "column_stacks": []]],
                      "commands": [], "requests": [], "notice": NSNull()],
            "panels": [], "application_menus": [],
            "layout": ["viewport": [1200, 900], "tab_bar_height": 36, "work_area": bounds, "status": bounds,
                       "groups": [["id": 7, "bounds": bounds]], "collapsed": [], "dividers": []],
            "header_presentation": ["height": 44, "items": []],
            "panel_measurements": [],
            "document_tabs": tabs(NSNull()),
            "workspace_update": ["revision": 10, "model_revision": 10, "content_revision": 10, "drag": NSNull()]
        ]))
        store.receive(.snapshot(completeGen1), nil)
        precondition(wakes > 2 && store.drawingTabs.view["storage_error"].isNull)

        let cameraSets = try! stream.receive(JSON(["camera": ["zoom": 2, "revision": 2], "document_tabs": tabs("disk full")]))
        precondition(cameraSets.update == .camera)
        store.receive(.snapshot(cameraSets), nil)
        precondition(store.drawingTabs.view["storage_error"].string == "disk full")

        let workspaceClears = try! stream.receive(JSON([
            "workspace_update": ["revision": 11, "model_revision": 10, "content_revision": 10, "drag": NSNull()],
            "document_tabs": tabs(NSNull())
        ]))
        precondition(workspaceClears.update == .workspace)
        store.receive(.snapshot(workspaceClears), nil)
        precondition(store.drawingTabs.view["storage_error"].isNull)

        let reflowSets = try! stream.receive(JSON([
            "workspace_update": ["revision": 12, "model_revision": 12, "content_revision": 10, "drag": NSNull()],
            "layout": ["viewport": [1200, 900], "tab_bar_height": 36, "work_area": bounds, "status": bounds,
                       "groups": [["id": 7, "bounds": bounds]], "collapsed": [], "dividers": []],
            "workspace_layout": ["bands": [["id": 1, "extent": 350]], "floating": [], "collapsed": [],
                                 "fit_tab_groups": [], "fit_height_groups": [], "column_stacks": []],
            "header_presentation": ["height": 44, "items": []],
            "camera": ["zoom": 2, "revision": 2],
            "panel_measurements": [],
            "document_tabs": tabs("quota")
        ]))
        precondition(reflowSets.update == .reflow)
        store.receive(.snapshot(reflowSets), nil)
        precondition(store.drawingTabs.view["storage_error"].string == "quota")

        let searchClears = try! stream.receive(JSON(["command_search": ["open": true], "document_tabs": tabs(NSNull())]))
        precondition(searchClears.update == .search)
        store.receive(.snapshot(searchClears), nil)
        precondition(store.drawingTabs.view["storage_error"].isNull)

        let presentationSets = try! stream.receive(JSON(["document_tabs": tabs("offline")]))
        precondition(presentationSets.update == .presentation)
        store.receive(.snapshot(presentationSets), nil)
        precondition(store.drawingTabs.view["storage_error"].string == "offline")

        let rollback = try! stream.receive(decoded(#"{"model_update":[[["state","revision"],2]]}"#))
        precondition(rollback.update == .update)
        store.receive(.snapshot(rollback), nil)
        precondition(store.drawingTabs.view["storage_error"].isNull)

        let completeGen2 = try! stream.receive(JSON([
            "namespace": 1,
            "state": ["revision": 1, "document_file": ["revision": 1, "epoch": 1, "close_ready": false],
                      "tabs": [["title": "Sketch", "width": 800, "height": 600]],
                      "camera": ["zoom": 1, "revision": 1], "commands": [], "requests": [], "notice": NSNull()],
            "panels": [], "application_menus": [],
            "document_tabs": ["selected": 1, "storage_error": NSNull(), "tabs": [["id": 1, "title": "Sketch"]],
                              "session_stamps": [["id": 1, "stamp": ["checkpoint": 1, "revision": 1]]]],
            "workspace_update": ["revision": 1, "model_revision": 1, "content_revision": 1, "drag": NSNull()]
        ]))
        store.receive(.snapshot(completeGen2), nil)
        var projectFilePublishes = 0
        let projectFileWatch = store.projectFiles.objectWillChange.sink { projectFilePublishes += 1 }
        defer { _ = projectFileWatch }
        let paintLift = try! stream.receive(decoded(#"{"model_update":[[["state","document_file","revision"],2],[["state","revision"],2]]}"#))
        store.receive(.snapshot(paintLift), nil)
        precondition(projectFilePublishes == 0 && !store.projectFiles.blocksEditor,
            "Revision-only stroke updates must not republish ProjectFiles")
        let closeApproved = try! stream.receive(decoded(#"{"model_update":[[["state","document_file","close_ready"],true],[["state","revision"],3]]}"#))
        store.receive(.snapshot(closeApproved), nil)
        precondition(projectFilePublishes == 1 && store.projectFiles.blocksEditor,
            "Changing close_ready must still publish ProjectFiles")
        let closeCleared = try! stream.receive(decoded(#"{"model_update":[[["state","document_file","close_ready"],false],[["state","revision"],4]]}"#))
        store.receive(.snapshot(closeCleared), nil)
        precondition(projectFilePublishes == 2 && !store.projectFiles.blocksEditor)
        precondition(store.drawingTabs.selectedDescription.contains("800")
            && store.drawingTabs.selectedDescription.contains("600"))
        let headerTitleWatch = watch {
            _ = store.documentTabs["tabs"].array.count
            _ = store.drawingTabs.selectedDescription
        }
        let steadyStampLift = try! stream.receive(decoded(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],5],[["document_tabs","session_stamps","0","stamp","revision"],5],[["state","document_file","revision"],5],[["state","revision"],5]]}"#))
        store.receive(.snapshot(steadyStampLift), nil)
        precondition(headerTitleWatch.value == 0,
            "Steady stroke updates must not wake single-drawing header title metrics")
        let sizeOnlyResize = try! stream.receive(decoded(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],6],[["document_tabs","session_stamps","0","stamp","revision"],6],[["state","tabs","0","width"],4000],[["state","tabs","0","height"],3000],[["state","revision"],6]]}"#))
        store.receive(.snapshot(sizeOnlyResize), nil)
        precondition(headerTitleWatch.value == 1
            && store.drawingTabs.selectedDescription.contains("4000")
            && store.drawingTabs.selectedDescription.contains("3000"),
            "Updating tabs[0] size with session_stamps must wake single-drawing header title metrics")
        let headerQuietAfterResize = watch {
            _ = store.documentTabs["tabs"].array.count
            _ = store.drawingTabs.selectedDescription
        }
        let postResizeLift = try! stream.receive(decoded(#"{"model_update":[[["document_tabs","session_stamps","0","stamp","checkpoint"],7],[["document_tabs","session_stamps","0","stamp","revision"],7],[["state","document_file","revision"],7],[["state","revision"],7]]}"#))
        store.receive(.snapshot(postResizeLift), nil)
        precondition(headerQuietAfterResize.value == 0,
            "Steady stroke updates after resize must keep header title metrics quiet")
        let settledWakes = wakes
        store.receive(.snapshot(completeGen1), nil)
        store.receive(.snapshot(completeGen1), "retired failure")
        store.receive(.snapshot(launchBootstrap), "retired bootstrap failure")
        precondition(wakes == settledWakes && store.failure == nil && store.interfaceLanguage == "en")
        store.receive(nil, nil)
        precondition(wakes == settledWakes + 1)
        print("EditorStore outer admission and mixed drawing-tab delivery checks passed")
    }
    #endif
}

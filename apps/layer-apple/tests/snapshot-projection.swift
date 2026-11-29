import Foundation
import Observation

@main struct SnapshotProjectionChecks {
    @MainActor static func main() throws {
        checkInitialActionsPublication()
        checkCanvasBarPublication()
        checkWorkspaceMotion()
        checkWorkspaceReflow()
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
        precondition(retained["brush"]["size"].number == 24 && retained["history"].uint == 0,
            "Retained snapshots must never become live mutable references")
        let unchanged = watch { _ = model.json.raw }
        let decoded = try JSON.decode(model.json.encoded())
        model.stage(decoded).forEach { $0.publish() }
        precondition(unchanged.value == 0, "Equivalent Foundation and Swift values must not invalidate views")
        let removed = watch { _ = model["brush"].isNull }
        update(["history": 1])
        precondition(removed.value == 1 && nullness.value == 0)
        let restored = watch { _ = model["brush"].isNull }
        update(["brush": NSNull(), "history": 1])
        precondition(restored.value == 1)
        update(NSNull())
        precondition(nullness.value == 1 && model.isNull)

        let wholeOnly = SnapshotProjection()
        let addedField = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON(["unread": NSNull()])).forEach { $0.publish() }
        precondition(addedField.value == 1 && wholeOnly["unread"].isNull)
        let removedField = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON([String: Any]())).forEach { $0.publish() }
        precondition(removedField.value == 1, "Whole reads must observe key presence even when both values are null")
        let unobservedField = watch { _ = wholeOnly.json }
        wholeOnly.stage(JSON(["new": ["nested": true]])).forEach { $0.publish() }
        precondition(unobservedField.value == 1 && wholeOnly["new"]["nested"].bool,
            "Whole reads must observe fields that no individual reader requested")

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
        precondition(redo.value == 0 && commands["redo"]["enabled"].bool,
            "Indexed reads preserve first-match semantics and ignore ordering")
        commandUpdate([["id": "undo", "enabled": true]])
        precondition(redo.value == 1 && commands["redo"].isNull)

        for (before, after): (Any, Any) in [(true, 1), (UInt64.max, UInt64.max - 1),
            (0.0, -0.0), (1.0, Double(1).nextUp), ([1, 2], [2, 1]), (NSNull(), false)] {
            update(["value": before])
            let changes = watch { _ = model["value"].raw }
            update(["value": after])
            precondition(changes.value == 1, "A distinct JSON value must invalidate its readers")
        }
        let editor = EditorSnapshotState()
        let first = JSON(["state": ["revision": 1, "camera": ["zoom": 1], "brush": ["size": 24],
                                   "commands": [["id": "undo", "enabled": false]]],
                          "panels": [["id": "toolbar", "enabled": false], ["id": "color", "enabled": true]],
                          "application_menus": [["id": "edit", "enabled": false]], "layout": ["width": 1200]])
        editor.receive(first)
        let untouched = watch {
            _ = editor.panel("color").raw; _ = editor.state["brush"].raw; _ = editor.snapshot["layout"].raw
        }
        let coherent = Changes()
        withObservationTracking({ _ = editor.command("undo")["enabled"].bool }, onChange: {
            MainActor.assumeIsolated {
                if editor.state["revision"].uint == 2 && editor.command("undo")["enabled"].bool
                    && editor.panel("toolbar")["enabled"].bool && editor.applicationMenu("edit")["enabled"].bool {
                    coherent.record()
                }
            }
        })
        let next = JSON(["state": ["revision": 2, "camera": ["zoom": 1], "brush": ["size": 24],
                                  "commands": [["id": "undo", "enabled": true]]],
                         "panels": [["id": "toolbar", "enabled": true], ["id": "color", "enabled": true]],
                         "application_menus": [["id": "edit", "enabled": true]], "layout": ["width": 1200]])
        editor.receive(next)
        precondition(coherent.value == 1 && untouched.value == 0,
            "Readers must see a coherent update without invalidating unrelated views")
        let command = watch { _ = editor.command("undo").raw }
        let panel = watch { _ = editor.panel("toolbar").raw }
        let menu = watch { _ = editor.applicationMenu("edit").raw }
        let camera = watch { _ = editor.state["camera"]["zoom"].number }
        let previous = editor.snapshot.json
        editor.receive(JSON(["camera": ["zoom": 2], "revision": 3]))
        precondition(camera.value == 1 && editor.snapshot["state"]["camera"]["zoom"].number == 2)
        precondition(command.value == 0 && panel.value == 0 && menu.value == 0 && untouched.value == 0)
        precondition(editor.state["revision"].uint == 3 && previous["state"]["revision"].uint == 2)
        editor.receive(JSON(["unrecognized": true]))
        precondition(editor.state["revision"].uint == 3)

        var fixtureCount = 0
        for path in CommandLine.arguments.dropFirst() {
            let fixtures = try JSON.decode(String(contentsOfFile: path, encoding: .utf8))
            for fixture in fixtures.array {
                let old = model.json, oldKey = old.stableKey
                model.stage(fixture).forEach { $0.publish() }
                precondition(model.json.stableKey == fixture.stableKey && old.stableKey == oldKey)
                editor.receive(fixture)
                if !fixture["state"].isNull {
                    precondition(editor.snapshot.json.stableKey == fixture.stableKey)
                    precondition(editor.state.json.stableKey == fixture["state"].stableKey)
                    for value in fixture["state"]["commands"].array {
                        precondition(editor.command(value["id"].string).stableKey == value.stableKey)
                    }
                    for value in fixture["panels"].array {
                        precondition(editor.panel(value["id"].string).stableKey == value.stableKey)
                    }
                    for value in fixture["application_menus"].array {
                        precondition(editor.applicationMenu(value["id"].string).stableKey == value.stableKey)
                    }
                } else if !fixture["camera"].isNull {
                    precondition(editor.state["camera"].stableKey == fixture["camera"].stableKey)
                }
                fixtureCount += 1
            }
        }
        print("Snapshot observation checks passed: fields, whole reads, presence, indexes, numeric fidelity and \(fixtureCount) wire fixtures")
    }

    @MainActor private static func checkWorkspaceMotion() {
        let editor = EditorSnapshotState()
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
        precondition(editor.receive(JSON(["workspace_update": update(11).raw])) == .ignored,
                     "A presentation cannot establish its own missing models")
        precondition(editor.receive(full(update(10))) == .full)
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
        precondition(editor.receive(JSON(["workspace_update": update(11, x: 120).raw])) == .workspace)
        precondition(moved.value == 1 && tab.value == 1 && identity.value == 0 && otherGroup.value == 0)
        precondition(camera.value == 0 && models.value == 0 && editor.state["revision"].uint == 10)
        precondition(editor.workspace.position(7)["x"].uint == 120 && retained["workspace_update"]["revision"].uint == 10)
        precondition(editor.receive(JSON(["workspace_update": update(12, x: 130).raw, "camera": ["zoom": 2]])) == .workspace)
        precondition(camera.value == 1 && models.value == 0 && editor.state["revision"].uint == 10)
        precondition(editor.snapshot["state"]["camera"]["zoom"].uint == 2 && editor.workspace.revision == 12)
        precondition(editor.receive(JSON(["camera": ["zoom": 3], "revision": 12])) == .camera)
        precondition(editor.state["revision"].uint == 10 && models.value == 0 && editor.workspace.revision == 12,
                     "A camera-only update after motion must not promote the retained model revision")
        let beforeRejected = editor.snapshot.json.stableKey
        let rejected = watch { _ = editor.workspace.position(7).raw; _ = editor.state["camera"].raw }
        for invalid in [update(11, x: 0), update(13, model: 9), update(13, model: 11)] {
            precondition(editor.receive(JSON(["workspace_update": invalid.raw, "camera": ["zoom": 99]])) == .ignored)
        }
        precondition(editor.receive(full(update(11, model: 9))) == .ignored)
        precondition(editor.receive(JSON(["workspace_update": ["revision": 13]])) == .ignored)
        precondition(rejected.value == 0 && editor.snapshot.json.stableKey == beforeRejected)
        let coherent = Changes()
        withObservationTracking({ _ = editor.workspace.position(7).raw }, onChange: {
            MainActor.assumeIsolated {
                if editor.state["revision"].uint == 13 && editor.workspace.modelRevision == 13
                    && editor.workspace.tab.isNull && editor.workspace.dropHint.isNull
                    && editor.workspace.position(7).isNull { coherent.record() }
            }
        })
        precondition(editor.receive(full(update(13, model: 13, dragging: false))) == .full)
        precondition(coherent.value == 1 && identity.value == 1 && otherGroup.value == 0)
        print("Workspace observation checks passed: retained models, per-group placement, tab visibility, optional camera, rejected revisions and coherent completion")
    }

    @MainActor private static func checkWorkspaceReflow() {
        let editor = EditorSnapshotState()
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
        precondition(editor.receive(packet()) == .ignored)
        precondition(editor.receive(full(10, width: 200)) == .full)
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
        precondition(editor.receive(packet()) == .reflow)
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
        for value in malformed { precondition(editor.receive(value) == .ignored && editor.snapshot.json.stableKey == accepted) }
        precondition(editor.receive(JSON(["workspace_update": update(12, model: 11, content: 9).raw])) == .ignored)
        precondition(editor.receive(JSON(["workspace_update": update(12, model: 11, content: 10).raw])) == .workspace)
        precondition(editor.workspace.modelRevision == 11 && editor.workspace.contentRevision == 10 && content.value == 0)
        precondition(editor.receive(full(13, width: 200)) == .full)
        precondition(editor.state["revision"].uint == 13 && editor.workspace.contentRevision == 13 && content.value == 1)
        precondition(editor.state["workspace"]["layout"]["bands"][0]["extent"].uint == 200)
        precondition(editor.state["workspace"]["layout"]["column_stacks"][0]["column"].uint == 7)
        precondition(editor.snapshot["header_presentation"]["items"][0]["bounds"]["width"].uint == 200)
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
        for (revision, phone) in [(14, true), (15, true), (16, false)] {
            let next = phonePacket(packet(revision, model: revision, content: 13, width: 350 + revision), phone: phone)
            let coherentPhone = Changes()
            withObservationTracking({ _ = editor.snapshot["layout"].raw }, onChange: {
                MainActor.assumeIsolated {
                    if phoneFields.keys.allSatisfy({ key in
                        editor.snapshot[key].stableKey == next[key].stableKey
                            && (editor.snapshot.json.object[key] != nil) == phone
                    }) { coherentPhone.record() }
                }
            })
            precondition(editor.receive(next) == .reflow)
            precondition(coherentPhone.value == 1 && editor.state["revision"].uint == 13)
            let retainedPhone = editor.snapshot.json
            precondition(editor.receive(JSON(["camera": ["zoom": revision]])) == .camera)
            for key in phoneFields.keys {
                precondition(editor.snapshot[key].stableKey == retainedPhone[key].stableKey)
                precondition((editor.snapshot.json.object[key] != nil) == phone)
            }
        }
        precondition(editor.receive(phonePacket(full(17, width: 200), phone: true)) == .full)
        for (key, value) in phoneFields { precondition(editor.snapshot[key].stableKey == JSON(value).stableKey) }
        precondition(editor.receive(full(18, width: 200)) == .full)
        precondition(phoneFields.keys.allSatisfy { editor.snapshot.json.object[$0] == nil })
        print("Workspace reflow checks passed: retained content, atomic geometry/camera/phone fields, incomplete/stale packet rejection and full completion")
    }
    @MainActor private static func checkInitialActionsPublication() {
        let editor = EditorSnapshotState()
        precondition(editor.receive(JSON(["state": ["revision": 4, "camera": ["zoom": 1]],
            "shaders_ready": true, "initial_actions_ready": false])) == .full)
        let retained = editor.snapshot.json
        let content = watch { _ = editor.state["revision"]; _ = editor.snapshot["shaders_ready"] }
        let camera = watch { _ = editor.state["camera"] }
        let ready = watch { _ = editor.snapshot["initial_actions_ready"] }
        precondition(editor.receive(JSON(["initial_actions_ready": true])) == .ignored)
        precondition(ready.value == 1 && editor.snapshot["initial_actions_ready"].bool)
        precondition(content.value == 0 && camera.value == 0 && !retained["initial_actions_ready"].bool)
        let unchanged = watch { _ = editor.snapshot.json }
        precondition(editor.receive(JSON(["initial_actions_ready": true])) == .ignored)
        precondition(unchanged.value == 0)
        let reset = watch { _ = editor.snapshot["initial_actions_ready"] }
        precondition(editor.receive(JSON(["revision": 4, "camera": ["zoom": 2], "initial_actions_ready": false])) == .camera)
        precondition(reset.value == 1 && !editor.snapshot["initial_actions_ready"].bool && camera.value == 1 && content.value == 0)
        precondition(editor.receive(JSON(["revision": 4, "camera": ["zoom": 3]])) == .camera)
        precondition(!editor.snapshot["initial_actions_ready"].bool && editor.state["revision"].uint == 4)
    }

    @MainActor private static func checkCanvasBarPublication() {
        let editor = EditorSnapshotState()
        let context: [String: Any] = ["kind": "selection", "generation": 1]
        func presentation(_ hold: Int, x: Int?) -> Any {
            let layout: Any = x.map { ["items": 2, "bounds": ["x": $0, "y": 500, "width": 300, "height": 36]] } ?? NSNull()
            return ["context": context, "hold": hold, "layout": layout]
        }
        func update(_ revision: Int, _ value: Any) -> JSON {
            JSON(["revision": revision, "model_revision": 10, "content_revision": 10, "drag": NSNull(), "canvas_bar": value])
        }
        precondition(editor.receive(JSON(["state": ["revision": 10, "camera": ["zoom": 1], "brush": ["size": 24]],
            "workspace_update": update(10, presentation(0, x: 100)).raw])) == .full)
        let content = watch { _ = editor.state["revision"].raw; _ = editor.state["brush"].raw }
        precondition(editor.receive(JSON(["workspace_update": update(11, presentation(2, x: nil)).raw])) == .workspace)
        precondition(editor.receive(JSON(["workspace_update": update(12, presentation(4, x: nil)).raw])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"].isNull && content.value == 0)
        let layout = watch { _ = editor.snapshot["workspace_update"]["canvas_bar"]["layout"].raw }
        precondition(editor.receive(JSON(["workspace_update": update(13, presentation(4, x: 200)).raw, "camera": ["zoom": 2]])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"]["bounds"]["x"].uint == 200)
        precondition(layout.value == 1 && content.value == 0 && editor.state["camera"]["zoom"].uint == 2)
        precondition(editor.receive(JSON(["camera": ["zoom": 3]])) == .camera)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"]["layout"]["bounds"]["x"].uint == 200)
        precondition(editor.receive(JSON(["workspace_update": update(12, NSNull()).raw])) == .ignored)
        precondition(editor.receive(JSON(["workspace_update": update(14, NSNull()).raw])) == .workspace)
        precondition(editor.snapshot["workspace_update"]["canvas_bar"].isNull && content.value == 0)
        print("Canvas bar projection checks passed: geometry-only/camera publication, retained content, stale rejection and removal")
    }

}

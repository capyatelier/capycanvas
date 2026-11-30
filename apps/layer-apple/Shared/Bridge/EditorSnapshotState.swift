import Foundation

enum NativeDelivery: @unchecked Sendable {
    case snapshot(SnapshotDelivery)
    case persistence(JSON)
    case displayPoll
    case workspaceWake
}

@MainActor final class EditorSnapshotState {
    private let stateFields = SnapshotProjection()
    private let snapshotFields = SnapshotProjection()
    private let documentFileFields = SnapshotProjection()
    private let documentTabsFields = SnapshotProjection()
    private let layerToolsFields = SnapshotProjection()
    private let editingLayerFields = SnapshotProjection()
    private let commands = SnapshotProjection()
    private let panels = SnapshotProjection()
    private let menus = SnapshotProjection()
    private let layerRowsSignal = SnapshotSignal()
    private var layerRowsValue = JSON()
    private var layerRowsArray: [JSON] = []
    private var generation: UInt64?
    private var newest: UInt64?
    let workspace = WorkspaceMotion()
    var state: SnapshotProjection { stateFields }
    var snapshot: SnapshotProjection { snapshotFields }
    var documentFile: SnapshotProjection { documentFileFields }
    var documentTabs: SnapshotProjection { documentTabsFields }
    var layerTools: SnapshotProjection { layerToolsFields }
    var editingLayer: SnapshotProjection { editingLayerFields }
    var layerRows: [JSON] { layerRowsSignal.read(); return layerRowsArray }
    func command(_ id: String) -> JSON { commands[id] }
    func panel(_ id: String) -> JSON { panels[id] }
    func applicationMenu(_ id: String) -> JSON { menus[id] }

    func accepts(_ delivery: SnapshotDelivery) -> Bool {
        if let newest, delivery.generation < newest { return false }
        if delivery.update == .ignored && delivery.kind == .presentation && delivery.model.isNull {
            return generation.map { delivery.generation > $0 } ?? true
        }
        return delivery.generation == generation || delivery.kind == .complete
    }

    func refreshesDrawingTabs(_ delivery: SnapshotDelivery, update: SnapshotDelivery.Update) -> Bool {
        update == .full || update == .update || (update != .ignored && delivery.touches(["document_tabs"]))
    }

    func deliver(
        _ delivery: NativeDelivery?,
        error: String?,
        displayPoll: () -> Void,
        workspaceWake: () -> Void,
        persistence: (JSON) -> Void,
        recordError: (String) -> Bool,
        applySnapshot: (SnapshotDelivery) -> Void,
        wake: () -> Void
    ) {
        switch delivery {
        case .displayPoll: displayPoll()
        case .workspaceWake: workspaceWake()
        case .persistence(let status): persistence(status)
        case .snapshot(let next):
            guard accepts(next) else { return }
            if let error { _ = recordError(error) }
            applySnapshot(next)
            wake()
        case nil:
            if let error {
                if recordError(error) { wake() }
                return
            }
            wake()
        }
    }

    @discardableResult func receive(_ delivery: SnapshotDelivery) -> SnapshotDelivery.Update {
        guard accepts(delivery) else { return .ignored }
        newest = max(newest ?? 0, delivery.generation)
        if delivery.generation != generation {
            guard delivery.kind == .complete else { return .ignored }
            generation = delivery.generation
        }
        guard delivery.update != .ignored else { return .ignored }
        let complete = delivery.kind == .complete
        let model = delivery.model, nextState = model["state"]
        let snapshotCandidates: Set<String>? = complete || delivery.paths.contains(where: \.isEmpty)
            ? nil : Set(delivery.paths.compactMap(\.first))
        let stateCandidates: Set<String>? = complete || delivery.paths.contains(where: { $0.isEmpty || $0 == ["state"] })
            ? nil : Set(delivery.paths.compactMap { $0.first == "state" && $0.count > 1 ? $0[1] : nil })
        var changes = stateFields.stage(nextState, candidates: stateCandidates)
        changes += snapshotFields.stage(model, candidates: snapshotCandidates)
        changes += stageNested(documentFileFields, from: nextState["document_file"], prefix: ["state", "document_file"], complete: complete, delivery: delivery)
        changes += stageNested(documentTabsFields, from: model["document_tabs"], prefix: ["document_tabs"], complete: complete, delivery: delivery)
        changes += stageNested(layerToolsFields, from: nextState["layer_tools"], prefix: ["state", "layer_tools"], complete: complete, delivery: delivery)
        changes += stageNested(editingLayerFields, from: nextState["layer_tools"]["editing_layer"], prefix: ["state", "layer_tools", "editing_layer"], complete: complete, delivery: delivery)
        if complete || delivery.touches(["state", "layers"]) {
            let nextLayers = nextState["layers"]
            let changed = !Self.sameLayerRows(layerRowsValue.raw, nextLayers.raw)
            layerRowsValue = nextLayers
            layerRowsArray = nextLayers.array
            if changed { changes.append(layerRowsSignal) }
        }
        if complete || delivery.touches(["state", "commands"]) {
            changes += commands.stage(SnapshotProjection.indexed(nextState["commands"]))
        }
        if complete || delivery.touches(["panels"]) {
            changes += panels.stage(SnapshotProjection.indexed(model["panels"]))
        }
        if complete || delivery.touches(["application_menus"]) {
            changes += menus.stage(SnapshotProjection.indexed(model["application_menus"]))
        }
        if complete || delivery.motion != nil {
            changes += workspace.stage(delivery.motion ?? model["workspace_update"])
        }
        changes.forEach { $0.publish() }
        return delivery.update
    }

    private func stageNested(
        _ projection: SnapshotProjection,
        from value: JSON,
        prefix: [String],
        complete: Bool,
        delivery: SnapshotDelivery
    ) -> [SnapshotSignal] {
        guard complete || delivery.touches(prefix) else { return [] }
        let full = complete || delivery.paths.contains { path in
            path.count <= prefix.count && prefix.starts(with: path)
        }
        let candidates: Set<String>? = full ? nil : Set(delivery.paths.compactMap { path in
            path.count > prefix.count && path.starts(with: prefix) ? path[prefix.count] : nil
        })
        return projection.stage(value, candidates: candidates)
    }

    private static let ignoredLayerFields: Set<String> = ["paint_revision", "mask_revision"]

    private static func sameLayerRows(_ left: Any, _ right: Any) -> Bool {
        guard let a = left as? NSArray, let b = right as? NSArray else {
            return SnapshotProjection.equal(left, right)
        }
        if a === b { return true }
        guard a.count == b.count else { return false }
        for index in 0..<a.count {
            guard sameLayerRow(a[index], b[index]) else { return false }
        }
        return true
    }

    private static func sameLayerRow(_ left: Any, _ right: Any) -> Bool {
        guard let a = left as? NSDictionary, let b = right as? NSDictionary else {
            return SnapshotProjection.equal(left, right)
        }
        if a === b { return true }
        var aCount = 0
        for key in a.allKeys {
            guard let name = key as? String else { return false }
            if ignoredLayerFields.contains(name) { continue }
            aCount += 1
            guard let leftValue = a[name], let rightValue = b[name],
                  SnapshotProjection.equal(leftValue, rightValue) else { return false }
        }
        var bCount = 0
        for key in b.allKeys {
            guard let name = key as? String else { return false }
            if ignoredLayerFields.contains(name) { continue }
            bCount += 1
        }
        return aCount == bCount
    }
}

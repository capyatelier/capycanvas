import Foundation

struct SnapshotDelivery: @unchecked Sendable {
    enum Kind: Sendable { case complete, update, presentation }
    enum Update: Sendable { case full, update, reflow, workspace, camera, search, presentation, ignored }
    let kind: Kind
    let update: Update
    let generation: UInt64
    let model: JSON
    let paths: [[String]]
    let motion: JSON?
    let packet: JSON

    func touches(_ path: [String]) -> Bool {
        kind == .complete || paths.contains { Self.related($0, path) }
    }
    func lookup(_ path: [String]) -> Any? { SnapshotStream.lookup(model.raw, path) }
    func value(_ path: [String]) -> JSON { JSON(lookup(path) ?? NSNull()) }
    static func related(_ a: [String], _ b: [String]) -> Bool {
        a.count <= b.count ? b.starts(with: a) : a.starts(with: b)
    }
}

struct WorkspaceGate {
    private(set) var modelRevision: UInt64?
    private(set) var contentRevision: UInt64?
    private(set) var revision: UInt64?
    func accepts(_ update: JSON, reflow: Bool) -> Bool {
        guard !update["model_revision"].isNull, !update["revision"].isNull else { return false }
        if let revision, update["revision"].uint < revision { return false }
        if let contentRevision {
            guard !update["content_revision"].isNull, contentRevision == update["content_revision"].uint else { return false }
        }
        if reflow {
            guard let contentRevision, let modelRevision, !update["content_revision"].isNull else { return false }
            return contentRevision == update["content_revision"].uint && update["model_revision"].uint >= modelRevision
        }
        return modelRevision == update["model_revision"].uint
    }
    mutating func adopt(_ update: JSON) {
        modelRevision = update.isNull ? nil : update["model_revision"].uint
        contentRevision = update["content_revision"].isNull ? nil : update["content_revision"].uint
        revision = update.isNull ? nil : update["revision"].uint
    }
}

struct SnapshotStream {
    static let sparseFields = ["bootstrap", "catalog", "language_generation", "workspace_view", "namespace"]
    private var canonical: Any?
    private var effective: Any = NSNull()
    private var divergence = Set<[String]>()
    private var local: [String: Any] = [:]
    private var namespace: UInt64?
    private var gate = WorkspaceGate()
    private(set) var generation: UInt64 = 0

    mutating func restart() {
        canonical = nil; effective = NSNull(); divergence = []; namespace = nil; gate = WorkspaceGate()
        generation &+= 1
    }

    static func lookup(_ root: Any?, _ path: [String]) -> Any? {
        var current = root
        for segment in path {
            guard let container = current else { return nil }
            if container is NSDictionary || container is [String: Any] {
                guard let value = JSON.member(container, segment) else { return nil }
                current = value
            } else if let index = Int(segment), String(index) == segment,
                      let value = JSON.element(container, index) {
                current = value
            } else {
                return nil
            }
        }
        return current
    }

    mutating func receive(_ packet: JSON, local updates: [String: Any] = [:]) throws -> SnapshotDelivery {
        guard let fields = packet.raw as? NSDictionary else { throw HostFailure(message: "A model publication is not an object") }
        let state = fields["state"], changes = fields["model_update"]
        guard state == nil || changes == nil else { throw HostFailure(message: "A publication is both a complete model and an update") }
        if state == nil, let named = fields["namespace"] {
            guard (named as? NSNumber)?.uint64Value == namespace else { throw HostFailure(message: "An update names another namespace") }
        }
        var paths = Set<[String]>()
        var kind = SnapshotDelivery.Kind.presentation, update = SnapshotDelivery.Update.ignored
        var motion: JSON?
        if let state {
            guard state is NSDictionary else { throw HostFailure(message: "A complete model has no state object") }
            guard let next = (fields["namespace"] as? NSNumber)?.uint64Value else { throw HostFailure(message: "A complete model names no namespace") }
            if let namespace {
                guard next >= namespace else { throw HostFailure(message: "A complete model belongs to an older namespace") }
                if next != namespace { generation &+= 1 }
            }
            namespace = next
            let model = fields.mutableCopy() as! NSMutableDictionary
            model.removeObjects(forKeys: Self.sparseFields)
            canonical = model.copy()
            gate = WorkspaceGate()
            (kind, update) = (.complete, .full)
        } else if let changes {
            guard let current = canonical else { throw HostFailure(message: "A model update arrived without its complete model") }
            let (next, replaced) = try Self.applying(changes, to: current)
            canonical = next
            paths.formUnion(replaced)
            (kind, update) = (.update, .update)
        }
        var sidebands = Set<[String]>()
        for (key, value) in updates where local[key] == nil || !SnapshotProjection.equal(local[key]!, value) {
            local[key] = value
            sidebands.insert([key])
        }
        if let canonical, kind != .presentation {
            paths.formUnion(divergence)
            paths.formUnion(sidebands)
            divergence = []
            effective = local.reduce(canonical) { Self.writing($0, [$1.key][...], $1.value) ?? $0 }
            let workspace = JSON(JSON.member(effective, "workspace_update") ?? NSNull())
            if kind == .complete || paths.contains(where: { SnapshotDelivery.related($0, ["workspace_update"]) }) {
                gate.adopt(workspace); motion = workspace
            }
        } else if canonical != nil {
            var written = Set<[String]>()
            (update, motion) = present(JSON(fields), &written)
            for path in sidebands where Self.writes(&effective, path, local[path[0]]) { written.insert(path) }
            if update == .ignored && !written.isEmpty { update = .presentation }
            divergence.formUnion(written.subtracting(sidebands))
            paths = written
        }
        return SnapshotDelivery(kind: kind, update: update, generation: generation, model: JSON(effective),
            paths: kind == .complete ? [] : Array(paths), motion: motion, packet: packet)
    }

    private mutating func present(_ packet: JSON, _ written: inout Set<[String]>) -> (SnapshotDelivery.Update, JSON?) {
        func set(_ path: [String], _ value: Any?) {
            if Self.writes(&effective, path, value) { written.insert(path) }
        }
        var update = SnapshotDelivery.Update.ignored
        var motion: JSON?
        let workspace = packet["workspace_update"]
        if packet.contains("command_search") {
            set(["state", "command_search"], packet["command_search"].raw)
            update = .search
        } else if !workspace.isNull {
            if !packet["layout"].isNull || !packet["workspace_layout"].isNull {
                if let dimensions = reflowDimensions(packet), gate.accepts(workspace, reflow: true) {
                    for (key, value) in dimensions { set(["state", "workspace", "layout", key], value) }
                    set(["state", "camera"], packet["camera"].raw)
                    for key in ["layout", "header_presentation", "panel_measurements", "workspace_update"] {
                        set([key], JSON.member(packet.raw, key))
                    }
                    for key in ["phone_tools", "phone_settings", "phone_sliders", "capy_caption"] {
                        if let value = JSON.member(packet.raw, key) { set([key], value) }
                        else if packet["layout"]["phone"].isNull { set([key], nil) }
                    }
                    gate.adopt(workspace); motion = workspace
                    update = .reflow
                }
            } else if gate.accepts(workspace, reflow: false) {
                set(["workspace_update"], workspace.raw)
                if !packet["camera"].isNull { set(["state", "camera"], packet["camera"].raw) }
                gate.adopt(workspace); motion = workspace
                update = .workspace
            }
        } else if !packet["camera"].isNull {
            set(["state", "camera"], packet["camera"].raw)
            if gate.modelRevision == nil, !packet["revision"].isNull { set(["state", "revision"], packet["revision"].raw) }
            update = .camera
        }
        if packet.contains("color_preview") {
            set(["color_preview"], packet["color_preview"].raw)
            if update == .ignored { update = .presentation }
        }
        for key in ["display_status", "document_tabs", "main_menu"] where packet.contains(key) {
            set([key], packet[key].raw)
            if update == .ignored { update = .presentation }
        }
        return (update, motion)
    }

    private func reflowDimensions(_ next: JSON) -> [String: Any]? {
        let current = JSON(effective)["state"]["workspace"], layout = next["layout"]
        guard current["layout"].raw is NSDictionary, layout.raw is NSDictionary,
            next["camera"].raw is NSDictionary, next["panel_measurements"].raw is NSArray,
            next["header_presentation"].raw is NSDictionary,
            ["groups", "dividers", "collapsed", "viewport"].allSatisfy({ layout[$0].raw is NSArray }),
            layout["work_area"].raw is NSDictionary, layout["status"].raw is NSDictionary,
            layout["tab_bar_height"].raw is NSNumber else { return nil }
        var dimensions: [String: Any] = [:]
        for key in ["bands", "floating", "collapsed", "fit_tab_groups", "fit_height_groups", "column_stacks"] {
            guard next["workspace_layout"][key].raw is NSArray else { return nil }
            dimensions[key] = next["workspace_layout"][key].raw
        }
        return dimensions
    }

    private final class Replacement {
        var value: Any?
        var children: [String: Replacement] = [:]
    }
    static func applying(_ changes: Any, to model: Any) throws -> (Any, [[String]]) {
        guard let pairs = changes as? NSArray else { throw HostFailure(message: "A model update is not a list") }
        let root = Replacement()
        var paths: [[String]] = []
        for pair in pairs {
            guard let pair = pair as? NSArray, pair.count == 2, let segments = pair[0] as? NSArray, segments.count > 0 else {
                throw HostFailure(message: "A model update pair is malformed")
            }
            var node = root, path: [String] = []
            for segment in segments {
                guard let key = segment as? String, node.value == nil else { throw HostFailure(message: "A model update path is malformed or conflicting") }
                path.append(key)
                if node.children[key] == nil { node.children[key] = Replacement() }
                node = node.children[key]!
            }
            guard node.value == nil, node.children.isEmpty else { throw HostFailure(message: "Model update paths conflict") }
            node.value = pair[1]
            paths.append(path)
        }
        return (paths.isEmpty ? model : try replacing(model, root), paths)
    }
    private static func replacing(_ value: Any, _ change: Replacement) throws -> Any {
        if let replacement = change.value { return replacement }
        if let object = value as? NSDictionary {
            let copy = object.mutableCopy() as! NSMutableDictionary
            for (key, child) in change.children {
                guard let current = object[key] else { throw HostFailure(message: "A model update names a missing field") }
                copy[key] = try replacing(current, child)
            }
            return copy.copy()
        }
        if let array = value as? NSArray {
            let copy = array.mutableCopy() as! NSMutableArray
            for (key, child) in change.children {
                guard let index = Int(key), String(index) == key, index >= 0, index < array.count else {
                    throw HostFailure(message: "A model update index is out of range")
                }
                copy[index] = try replacing(array[index], child)
            }
            return copy.copy()
        }
        throw HostFailure(message: "A model update path crosses a value")
    }
    private static func writes(_ root: inout Any, _ path: [String], _ value: Any?) -> Bool {
        guard let next = writing(root, path[...], value) else { return false }
        root = next
        return true
    }
    static func writing(_ root: Any, _ path: ArraySlice<String>, _ value: Any?) -> Any? {
        guard let key = path.first else { return value }
        if let object = root as? NSDictionary {
            let copy = object.mutableCopy() as! NSMutableDictionary
            if path.count == 1 {
                if let value { copy[key] = value } else { copy.removeObject(forKey: key) }
            } else {
                guard let child = object[key], let next = writing(child, path.dropFirst(), value) else { return nil }
                copy[key] = next
            }
            return copy.copy()
        }
        if let array = root as? NSArray, let index = Int(key), String(index) == key, index >= 0, index < array.count, path.count > 1 {
            guard let next = writing(array[index], path.dropFirst(), value) else { return nil }
            let copy = array.mutableCopy() as! NSMutableArray
            copy[index] = next
            return copy.copy()
        }
        return nil
    }
}

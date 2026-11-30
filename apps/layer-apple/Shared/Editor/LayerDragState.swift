import Foundation

struct LayerDropHit: Equatable, Sendable {
    let target: UInt64
    let fraction: Double
    let surface: String
}

struct LayerRowInputs: Equatable, Sendable {
    let rows: [String]
    let dragRevision: UInt64?

    @MainActor static func read(layers: [JSON], state: SnapshotProjection, swiped: UInt64?, dragging: Bool) -> LayerRowInputs {
        let rows = layers.map { row in
            let id = row["id"].uint
            let key = "\(id):\(row["can_drop_below"].bool):\(row["drag_from_handle"].bool):\(row["drag_from_body"].stableKey)"
            return swiped == id ? key + ":\(row["swipe_actions"].stableKey):\(row["right_swipe"].isNull)" : key
        }
        return LayerRowInputs(rows: rows, dragRevision: dragging ? state["revision"].uint : nil)
    }
}

struct LayerDropPreview: Equatable, Sendable {
    let id: UInt64
    var hit: LayerDropHit?
    var target: UInt64?
    var position: String?
    var effectOwner: UInt64?
    var revision: UInt64
    var request = UUID()

    mutating func prepare(hit: LayerDropHit?, revision: UInt64, refresh: Bool) -> UUID? {
        if !refresh && self.hit == hit && self.revision == revision { return nil }
        self.hit = hit
        self.revision = revision
        target = nil
        position = nil
        effectOwner = nil
        let next = UUID()
        request = next
        return hit == nil ? nil : next
    }

    mutating func apply(
        _ result: JSON,
        request: UUID,
        expectedEpoch: UInt64,
        currentEpoch: UInt64,
        expectedRevision: UInt64,
        currentRevision: UInt64,
        layers: [JSON]
    ) -> Bool {
        guard self.request == request,
              currentEpoch == expectedEpoch,
              currentRevision == expectedRevision,
              revision == expectedRevision,
              result["epoch"].uint == expectedEpoch,
              let hit,
              layers.contains(where: { $0["id"].uint == hit.target }) else { return false }
        if !result["position"].isNull && !result["target"].isNull {
            target = result["target"].uint
            position = result["position"].string
            effectOwner = result["effect_owner"].isNull ? nil : result["effect_owner"].uint
        }
        return true
    }

    func needsRevalidation(currentRevision: UInt64, currentHit: LayerDropHit?) -> Bool {
        revision != currentRevision || hit != currentHit
    }
}

import SwiftUI
import UniformTypeIdentifiers

/// Native transport/hit coordinates only. Shared queries and task capture own
/// layer insertion rules and the camera-to-document conversion.
struct PhotoDropTarget: ViewModifier {
    @ObservedObject var store: EditorStore
    var row: UInt64?
    @Environment(\.displayScale) private var scale
    @StateObject private var feedback = PhotoDropFeedback()
    @Environment(\.editorPalette) private var palette
    @State private var height: CGFloat = 0
    func body(content: Content) -> some View {
        content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
            .onDrop(of: PhotoDropDelegate.types,
                delegate: PhotoDropDelegate(store: store, row: row, height: height, scale: scale, feedback: feedback))
            .overlay {
                if row != nil, let position = feedback.position {
                    if position == "into" {
                        Rectangle().stroke(palette.accent, lineWidth: 2).allowsHitTesting(false)
                    } else {
                        VStack(spacing: 0) {
                            if position == "below" { Spacer(minLength: 0) }
                            Rectangle().fill(palette.accent).frame(height: 2)
                            if position == "above" { Spacer(minLength: 0) }
                        }.allowsHitTesting(false)
                    }
                }
            }
            .onChange(of: feedback.active ? PhotoDropFeedback.target(store) : nil) { _, next in
                if let next, next != feedback.target { feedback.clear() }
            }
            .onDisappear { feedback.clear() }
    }
}

@MainActor final class PhotoDropFeedback: ObservableObject {
    @Published private var hint: JSON?
    var position: String? { hint.flatMap { $0["position"].isNull ? nil : $0["position"].string } }
    var allowed: Bool { hint == nil || position != nil }
    private var generation: UInt64 = 0
    private var fraction: Double?
    private(set) var target: String?
    var active: Bool { fraction != nil }
    func clear() { generation &+= 1; hint = nil; fraction = nil; target = nil }
    static func target(_ store: EditorStore) -> String {
        let rows = store.state["layers"].array.map { row in
            ["id", "locked", "visible", "group", "depth", "collapsed"].map { row[$0].raw }
        }
        return JSON([store.state["document_file"]["epoch"].raw, rows]).stableKey
    }
    func update(_ store: EditorStore, row: UInt64, fraction: Double) {
        guard self.fraction != fraction else { return }
        let captured = Self.target(store)
        self.fraction = fraction; hint = nil; target = captured
        generation &+= 1
        let request = generation
        store.query(["type": "image_layer_drop", "target": row, "fraction": fraction]) { [weak self, weak store] value in
            guard let self, let store, generation == request, Self.target(store) == captured else { return }
            hint = value
        }
    }
}

private struct PhotoDropDelegate: DropDelegate {
    let store: EditorStore
    let row: UInt64?
    let height: CGFloat
    let scale: CGFloat
    let feedback: PhotoDropFeedback
    static let types: [UTType] = [UTType.fileURL, .capyProject] + UTType.capyPhotoTypes
    func validateDrop(info: DropInfo) -> Bool {
        !store.projectFiles.busy && info.hasItemsConforming(to: Self.types)
            && store.projectFiles.dropAvailable(info.itemProviders(for: Self.types), layer: row != nil)
    }
    private func fraction(_ info: DropInfo) -> Double {
        Double(min(1, max(0, info.location.y / max(1, height))))
    }
    func dropEntered(info: DropInfo) {
        if let row { feedback.update(store, row: row, fraction: fraction(info)) }
    }
    func dropUpdated(info: DropInfo) -> DropProposal? {
        guard validateDrop(info: info) else { return DropProposal(operation: .cancel) }
        if let row { feedback.update(store, row: row, fraction: fraction(info)) }
        return DropProposal(operation: row == nil || feedback.allowed ? .copy : .cancel)
    }
    func dropExited(info: DropInfo) { feedback.clear() }
    func performDrop(info: DropInfo) -> Bool {
        defer { feedback.clear() }
        guard validateDrop(info: info) else { return false }
        let placement: JSON
        if let row { placement = JSON(["layer": ["target": row, "fraction": fraction(info)]]) }
        else { placement = JSON(["screen": ["x": Double(info.location.x * scale), "y": Double(info.location.y * scale)]]) }
        return store.projectFiles.drop(info.itemProviders(for: Self.types), placement: placement)
    }
}

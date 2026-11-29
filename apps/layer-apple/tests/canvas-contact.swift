import AppKit
import Combine

@main struct CanvasContactChecks {
    @MainActor static func main() async throws {
        _ = NSApplication.shared
        for platform: UInt32 in [0, 1] {
            let store = EditorStore(platform: platform, persistence: EditorPersistence(root: nil))
            try await wait("Initial editor", failure: { store.failure }) { !store.state.isNull && !store.catalog.isNull }
            var publications: [String] = []
            let observed: [(String, ObservableObjectPublisher)] = [("editor", store.objectWillChange),
                ("layer swipe", store.layerSwipe.objectWillChange), ("palettes", store.palettes.objectWillChange),
                ("workspace", store.workspace.objectWillChange), ("slider preview", store.workspace.sliderPreview.objectWillChange),
                ("notice", store.notice.objectWillChange)]
            let observations = observed.map { name, publisher in publisher.sink { publications.append(name) } }
            defer { withExtendedLifetime(observations) {} }
            store.canvasContactBegan()
            try require(publications.isEmpty, "A pen-down with nothing open must not publish: \(publications)")
            store.layerSwipe.owner = UUID(); store.layerSwipe.layer = 1; store.layerSwipe.offset = 40
            store.notice.publish(JSON(["id": 1, "text": "Notice", "actions": []]))
            publications.removeAll()
            store.canvasContactBegan()
            try require(Set(publications) == ["layer swipe", "notice"] && store.layerSwipe.owner == nil
                && store.layerSwipe.offset == 0 && store.notice.notice.isNull,
                "A pen-down closes an open row swipe and notice and publishes only them: \(publications)")
            publications.removeAll()
            store.canvasContactBegan()
            try require(publications.isEmpty, "A pen-down after closing must not publish again: \(publications)")
            print("PASS: platform \(platform), pen-down publishes only the swipe and notice it closes")
        }
    }
}

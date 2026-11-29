import SwiftUI
#if canImport(AppKit)
import AppKit
#else
import UIKit
#endif

@MainActor enum ToolActivation {
    private static var last: (store: ObjectIdentifier, anchor: String, source: String, time: TimeInterval)?
    #if os(iOS)
    static var pointer: (source: String, time: TimeInterval, token: UUID)?
    #endif
    static func activate(_ control: JSON, anchor: [String: Any], doubleClick: Bool, store: EditorStore, normally: () -> Void) {
        let picker = control["kind"].string == "color_picker"
            || control["kind"].string == "command" && control["command"].string == "eyedropper"
        guard picker || doubleClick, let pointer = pointerActivation else { last = nil; normally(); return }
        let key = JSON(anchor).stableKey
        if let last, last.store == ObjectIdentifier(store), last.anchor == key, last.source == pointer.source,
            pointer.time >= last.time, pointer.time - last.time <= interval {
            self.last = nil
            if picker { store.dispatch(["type": "color_picker", "action": ["kind": "settings", "anchor": anchor]]) }
            else { store.dispatch(["type": "double_click_tool", "control": control.raw]) }
        } else {
            last = (ObjectIdentifier(store), key, pointer.source, pointer.time)
            normally()
        }
    }
    private static var interval: TimeInterval {
        #if canImport(AppKit)
        NSEvent.doubleClickInterval
        #else
        0.35
        #endif
    }
    private static var pointerActivation: (source: String, time: TimeInterval)? {
        #if canImport(AppKit)
        guard let event = NSApp.currentEvent, [.leftMouseUp, .leftMouseDown, .tabletPoint].contains(event.type) else { return nil }
        return (event.pointerSubtype == .tabletPoint ? "pen" : "mouse", event.timestamp)
        #else
        defer { pointer = nil }
        return pointer.map { ($0.source, $0.time) }
        #endif
    }
}

extension View {
    func tracksToolActivation() -> some View {
        #if os(iOS)
        background(ToolPointerInput().allowsHitTesting(false))
        #else
        self
        #endif
    }
}

#if os(iOS)
private struct ToolPointerInput: UIViewRepresentable {
    func makeUIView(context: Context) -> ObserverView { ObserverView() }
    func updateUIView(_ view: ObserverView, context: Context) {}
    static func dismantleUIView(_ view: ObserverView, coordinator: ()) { view.detach() }
    final class ObserverView: UIView {
        private weak var pointer: Pointer?
        override init(frame: CGRect) { super.init(frame: frame); isUserInteractionEnabled = false }
        required init?(coder: NSCoder) { fatalError("Use init(frame:)") }
        override func didMoveToWindow() {
            super.didMoveToWindow(); detach(); pointer = window.map(Pointer.observer(in:)); pointer?.markers.add(self)
        }
        func detach() { pointer?.retire(self); pointer = nil }
    }
    final class Pointer: UIGestureRecognizer, UIGestureRecognizerDelegate {
        private static var observerKey: UInt8 = 0
        private struct Owner {
            weak var touch: UITouch?
            weak var marker: ObserverView?
            let token: UUID
        }
        fileprivate let markers = NSHashTable<ObserverView>.weakObjects()
        private var owners: [Owner] = []
        static func observer(in window: UIWindow) -> Pointer {
            if let pointer = objc_getAssociatedObject(window, &observerKey) as? Pointer { return pointer }
            let pointer = Pointer(target: nil, action: nil)
            pointer.delegate = pointer; pointer.cancelsTouchesInView = false
            pointer.delaysTouchesBegan = false; pointer.delaysTouchesEnded = false
            pointer.requiresExclusiveTouchType = false
            pointer.allowedTouchTypes = [UITouch.TouchType.direct, .pencil, .indirectPointer].map { NSNumber(value: $0.rawValue) }
            window.addGestureRecognizer(pointer)
            objc_setAssociatedObject(window, &observerKey, pointer, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return pointer
        }
        private func marker(for touch: UITouch) -> ObserverView? {
            markers.allObjects.first { $0.window === touch.window && $0.bounds.contains(touch.location(in: $0)) }
        }
        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool { marker(for: touch) != nil }
        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
            guard event.buttonMask.isEmpty || event.buttonMask.contains(.primary) else { return }
            for touch in touches {
                guard let marker = marker(for: touch) else { continue }
                let token = UUID()
                owners.append(Owner(touch: touch, marker: marker, token: token))
                ToolActivation.pointer = (touch.type == .pencil ? "pen" : touch.type == .indirectPointer ? "mouse" : "touch", touch.timestamp, token)
            }
        }
        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) {
            for index in owners.indices where owners[index].touch.map({ touches.contains($0) }) == true {
                owners[index].touch = nil
                let token = owners[index].token
                DispatchQueue.main.async { [weak self] in
                    if ToolActivation.pointer?.token == token { ToolActivation.pointer = nil }
                    self?.owners.removeAll { $0.token == token }
                }
            }
        }
        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
            retire { $0.touch.map({ touches.contains($0) }) == true }
        }
        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent) { ToolActivation.pointer = nil }
        override func canPrevent(_ preventedGestureRecognizer: UIGestureRecognizer) -> Bool { false }
        override func canBePrevented(by preventingGestureRecognizer: UIGestureRecognizer) -> Bool { false }
        fileprivate func retire(_ marker: ObserverView) {
            markers.remove(marker)
            let last = markers.allObjects.isEmpty
            retire { last || $0.marker === marker }
            guard last, let window = view else { return }
            window.removeGestureRecognizer(self)
            objc_setAssociatedObject(window, &Self.observerKey, nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        }
        private func retire(where matches: (Owner) -> Bool) {
            for owner in owners where matches(owner) && ToolActivation.pointer?.token == owner.token { ToolActivation.pointer = nil }
            owners.removeAll(where: matches)
        }
    }
}
#endif

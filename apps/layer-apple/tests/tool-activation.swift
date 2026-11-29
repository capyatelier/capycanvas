import SwiftUI
import UIKit

@MainActor final class EditorStore {
    var dispatched: [String] = []
    func dispatch(_ value: [String: Any]) { dispatched.append(value["type"] as? String ?? "") }
}

private final class SuppliedTouch: UITouch {
    let target: UIView
    let point: CGPoint
    let kind: UITouch.TouchType
    let time: TimeInterval
    init(_ target: UIView, at point: CGPoint, type: UITouch.TouchType = .pencil, time: TimeInterval = 1) {
        self.target = target; self.point = point; kind = type; self.time = time; super.init()
    }
    override var view: UIView? { target }
    override var window: UIWindow? { target.window }
    override var type: UITouch.TouchType { kind }
    override var timestamp: TimeInterval { time }
    override func location(in view: UIView?) -> CGPoint { target.convert(point, to: view) }
}

private final class SuppliedEvent: UIEvent {
    var buttons: UIEvent.ButtonMask = []
    override var buttonMask: UIEvent.ButtonMask { buttons }
}

@MainActor private final class ToolCount: ObservableObject { @Published var tiles = 1 }

private struct ToolTiles: View {
    @ObservedObject var count: ToolCount
    var body: some View {
        VStack(spacing: 0) {
            ForEach(0..<count.tiles, id: \.self) { _ in Color.clear.frame(width: 80, height: 40).tracksToolActivation() }
        }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

@main final class ToolActivationChecks: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Tool activation", sessionRole: session.role)
        configuration.delegateClass = ToolActivationScene.self
        return configuration
    }
}

@MainActor final class ToolActivationScene: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private let count = ToolCount()
    struct Failure: Error, CustomStringConvertible { let description: String }

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: ToolTiles(count: count))
        window.rootViewController = host
        window.makeKeyAndVisible()
        self.window = window
        Task { @MainActor in
            do {
                try await Task.sleep(for: .milliseconds(300))
                try await check(host.view)
                print("PASS: tool activation uses one window observer with per-contact ownership")
            } catch { print("FAIL: \(error)"); fflush(stdout); exit(1) }
            fflush(stdout); exit(0)
        }
    }

    private func require(_ value: Bool, _ message: String) throws {
        if !value { throw Failure(description: message) }
    }
    private func settle() async throws { try await Task.sleep(for: .milliseconds(100)) }
    private func markers(_ view: UIView) -> [UIView] {
        (String(describing: type(of: view)) == "ObserverView" ? [view] : []) + view.subviews.flatMap(markers)
    }

    private func check(_ root: UIView) async throws {
        func observers(_ host: UIWindow? = nil) -> [UIGestureRecognizer] {
            (host ?? window)?.gestureRecognizers?.filter { String(describing: type(of: $0)) == "Pointer" } ?? []
        }
        try require(observers().count == 1, "One marked tool attaches one window observer")
        count.tiles = 12
        try await settle()
        let tiles = markers(root).sorted { $0.convert($0.bounds, to: root).minY < $1.convert($1.bounds, to: root).minY }
        try require(tiles.count == 12, "Every marked tool mounts its marker: \(tiles.count)")
        try require(observers().count == 1, "Twelve marked tools share one window observer: \(observers().count)")
        let observer = observers()[0]
        func center(_ index: Int) -> CGPoint {
            let frame = tiles[index].convert(tiles[index].bounds, to: root)
            return CGPoint(x: frame.midX, y: frame.midY)
        }
        let canvas = UIView(frame: CGRect(x: 200, y: 0, width: 300, height: 600))
        root.addSubview(canvas)
        defer { canvas.removeFromSuperview() }
        var time: TimeInterval = 1
        func touch(_ index: Int?, type: UITouch.TouchType = .pencil) -> SuppliedTouch {
            time += 0.05
            return index.map { SuppliedTouch(root, at: center($0), type: type, time: time) }
                ?? SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100), type: type, time: time)
        }
        func admitted(_ touch: UITouch) -> Bool { observer.delegate?.gestureRecognizer?(observer, shouldReceive: touch) ?? true }
        func begin(_ touch: UITouch, buttons: UIEvent.ButtonMask = []) {
            let event = SuppliedEvent(); event.buttons = buttons
            if admitted(touch) { observer.touchesBegan([touch], with: event) }
        }
        let store = EditorStore()
        var normal = 0
        func activate(_ index: Int) {
            ToolActivation.activate(JSON(["kind": "tool"]), anchor: ["kind": "tile", "tile": index], doubleClick: true, store: store) { normal += 1 }
        }

        let miss = touch(nil)
        try require(!admitted(miss), "A contact outside every marked tool is refused at admission")
        try require(admitted(touch(3)), "A contact on a marked tool is admitted")
        begin(miss)
        let first = touch(0); begin(first)
        try require(ToolActivation.pointer?.source == "pen", "A marked Down beside a held miss still records its pointer")
        activate(0); observer.touchesEnded([first], with: SuppliedEvent())
        let second = touch(0); begin(second)
        activate(0); observer.touchesEnded([second], with: SuppliedEvent())
        try require(normal == 1 && store.dispatched == ["double_click_tool"], "A second pen press on the same tool double-activates it")
        try await settle()
        try require(ToolActivation.pointer == nil, "Each release clears its pointer after the button action")

        let finger = touch(1, type: .direct); begin(finger)
        try require(ToolActivation.pointer?.source == "touch", "Finger presses record their own source")
        observer.touchesEnded([finger], with: SuppliedEvent())
        try require(ToolActivation.pointer?.source == "touch", "A release keeps the pointer for this turn's button action")
        try await settle()
        try require(ToolActivation.pointer == nil, "The queued clear retires a released pointer")

        let older = touch(1), newer = touch(2)
        begin(older); begin(newer)
        let current = ToolActivation.pointer?.token
        observer.touchesEnded([older], with: SuppliedEvent())
        try await settle()
        try require(current != nil && ToolActivation.pointer?.token == current, "An older release never clears a newer pointer")
        observer.touchesCancelled([older], with: SuppliedEvent())
        try require(ToolActivation.pointer?.token == current, "Cancelling an ended contact leaves the newer pointer")
        observer.touchesCancelled([newer], with: SuppliedEvent())
        try require(ToolActivation.pointer == nil, "Cancelling the newer contact clears its pointer")

        begin(touch(4), buttons: .secondary)
        try require(ToolActivation.pointer == nil, "A secondary press records no pointer")
        begin(touch(4))
        observer.pressesBegan([], with: UIPressesEvent())
        try require(ToolActivation.pointer == nil, "A key press clears the pointer")

        let removed = touch(11), kept = touch(10), removedPoint = center(11)
        begin(removed); begin(kept)
        let keptToken = ToolActivation.pointer?.token
        count.tiles = 11
        try await settle()
        try require(ToolActivation.pointer?.token == keptToken, "Removing an older contact's tool leaves the newer pointer")
        count.tiles = 10
        try await settle()
        try require(ToolActivation.pointer == nil, "Removing the tool that owns the pointer clears it")
        try require(!admitted(SuppliedTouch(root, at: removedPoint, time: time)), "A removed tool no longer admits contacts")
        observer.touchesEnded([removed, kept], with: SuppliedEvent())
        try require(observers().count == 1, "Removing tools keeps the shared window observer")

        guard let scene = window?.windowScene else { throw Failure(description: "The fixture window has a scene") }
        let otherCount = ToolCount(), other = UIWindow(windowScene: scene)
        let otherHost = UIHostingController(rootView: ToolTiles(count: otherCount))
        other.rootViewController = otherHost; other.isHidden = false
        defer { other.isHidden = true; other.rootViewController = nil }
        count.tiles = 0
        try await settle()
        guard let otherObserver = observers(other).first, let otherTile = markers(otherHost.view).first else {
            throw Failure(description: "The second window mounts its marked tool")
        }
        let otherCenter = otherTile.convert(CGPoint(x: otherTile.bounds.midX, y: otherTile.bounds.midY), to: otherHost.view)
        let otherStore = EditorStore()
        func tap(_ release: Bool, beforeAction: () -> Void = {}) {
            time += 0.15
            let touch = SuppliedTouch(otherHost.view, at: otherCenter, time: time)
            if otherObserver.delegate?.gestureRecognizer?(otherObserver, shouldReceive: touch) ?? true {
                otherObserver.touchesBegan([touch], with: SuppliedEvent())
            }
            beforeAction()
            ToolActivation.activate(JSON(["kind": "tool"]), anchor: ["kind": "tile", "window": "other"], doubleClick: true, store: otherStore) {}
            if release { otherObserver.touchesEnded([touch], with: SuppliedEvent()) }
        }
        tap(true)
        try await settle()
        tap(false) { for empty in observers() { empty.pressesBegan([], with: UIPressesEvent()) } }
        try require(otherStore.dispatched == ["double_click_tool"],
            "A window whose last marked tool was removed cannot clear another window's pending double tap")
        try require(observers().isEmpty, "Removing a window's last marked tool removes its observer")
        count.tiles = 1
        try await settle()
        guard let remounted = markers(root).first else { throw Failure(description: "The remounted tool has a marker") }
        let touch = SuppliedTouch(remounted, at: CGPoint(x: remounted.bounds.midX, y: remounted.bounds.midY), time: time + 1)
        try require(observers().count == 1 && observers()[0].delegate?.gestureRecognizer?(observers()[0], shouldReceive: touch) == true,
            "Remounting a marked tool attaches one working observer")
    }
}

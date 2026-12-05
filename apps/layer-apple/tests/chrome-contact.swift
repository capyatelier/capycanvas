import SwiftUI
import UIKit

final class CanvasView: UIView {}

private final class SuppliedTouch: UITouch {
    let target: UIView
    override var timestamp: TimeInterval { 1.75 }
    var point: CGPoint
    init(_ target: UIView, at point: CGPoint) { self.target = target; self.point = point; super.init() }
    override var view: UIView? { target }
    override var window: UIWindow? { target.window }
    override func location(in view: UIView?) -> CGPoint { target.convert(point, to: view) }
}

@main final class ChromeContactChecks: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Chrome contacts", sessionRole: session.role)
        configuration.delegateClass = ChromeContactScene.self
        return configuration
    }
}

@MainActor final class ChromeContactScene: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private var actions: [String] = []
    struct Failure: Error, CustomStringConvertible { let description: String }

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        let host = UIHostingController(rootView: Color.clear.editorChromeContact { [weak self] point, held in
            self?.actions.append(point == nil ? "end:\(held)" : "begin:\(held)")
            return (point?.y ?? .infinity) < 200
        })
        window.rootViewController = host
        window.makeKeyAndVisible()
        self.window = window
        Task { @MainActor in
            do {
                try await Task.sleep(for: .milliseconds(300))
                try await check(host.view)
                print("PASS: chrome contacts ignore canvas touches and end chrome contacts over the canvas")
            } catch { print("FAIL: \(error)"); fflush(stdout); exit(1) }
            fflush(stdout); exit(0)
        }
    }

    private func check(_ root: UIView) async throws {
        guard let recognizer = window?.gestureRecognizers?.first(where: { String(describing: type(of: $0)) == "ChromeContacts" }) else {
            throw Failure(description: "The chrome contact observer must attach to the window")
        }
        let chrome = UIView(frame: CGRect(x: 0, y: 80, width: 400, height: 80)), canvas = CanvasView(frame: CGRect(x: 0, y: 300, width: 400, height: 300))
        root.addSubview(canvas); root.addSubview(chrome)
        func settle() async throws { try await Task.sleep(for: .milliseconds(50)) }
        func expect(_ expected: [String], _ message: String) throws {
            guard actions == expected else { throw Failure(description: "\(message): \(actions)") }
            actions.removeAll()
        }
        func require(_ value: Bool, _ message: String) throws { if !value { throw Failure(description: message) } }
        func admitted(_ touch: UITouch) -> Bool { recognizer.delegate?.gestureRecognizer?(recognizer, shouldReceive: touch) ?? true }
        var tracked = Set<UITouch>()
        func begin(_ touch: UITouch) { if admitted(touch) { tracked.insert(touch); recognizer.touchesBegan([touch], with: UIEvent()) } }
        func end(_ touch: UITouch, cancelled: Bool = false) {
            guard tracked.remove(touch) != nil else { return }
            if cancelled { recognizer.touchesCancelled([touch], with: UIEvent()) } else { recognizer.touchesEnded([touch], with: UIEvent()) }
        }
        let color = ColorTouchSurface()
        var packets: [[String: Any]] = []
        color.send = { packets.append($0) }
        guard let wheel = PanelTouchRecognizer.attach(nil, to: chrome, surface: color, retire: {}),
              let arc = PanelTouchRecognizer.attach(nil, to: root, surface: color, retire: {}) else { throw Failure(description: "Missing panel capture") }
        let first = SuppliedTouch(chrome, at: CGPoint(x: 5, y: 7)), second = SuppliedTouch(chrome, at: CGPoint(x: 12, y: 8))
        wheel.touchesBegan([first], with: UIEvent()); arc.touchesBegan([second], with: UIEvent())
        wheel.touchesEnded([first], with: UIEvent())
        try require(arc.canPrevent(wheel), "A staggered lift keeps the second contact captured")
        _ = PanelTouchRecognizer.attach(arc, to: root, surface: nil, retire: {})
        let at = second.location(in: nil), scale = root.window?.screen.scale ?? 1
        try require(packets.map { $0["phase"] as? String } == ["down", "down", "up", "cancel"]
            && packets.last?["position"] as? [Double] == [Double(at.x * scale), Double(at.y * scale)]
            && packets.last?["time_ns"] as? UInt64 == 1_750_000_000, "Detaching must retire the original touch at its native sample")
        let pen = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        try require(!admitted(pen), "The window chrome observer refuses a canvas contact at admission")
        begin(pen); end(pen)
        try await settle(); recognizer.reset()
        try expect([], "A canvas lift must not refresh chrome")
        let cancelled = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        begin(cancelled); end(cancelled, cancelled: true)
        try await settle(); recognizer.reset()
        try expect([], "A cancelled canvas contact must not refresh chrome")
        let header = SuppliedTouch(chrome, at: CGPoint(x: 100, y: 40))
        try require(admitted(header), "The window chrome observer admits a chrome contact")
        begin(header)
        let lift = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        begin(lift); end(lift)
        try await settle()
        try expect(["begin:true"], "A canvas lift must keep a held chrome contact")
        header.point = CGPoint(x: 100, y: 360)
        end(header)
        try await settle(); recognizer.reset()
        try expect(["end:false"], "A chrome contact released over the canvas must end once")
        let held = SuppliedTouch(chrome, at: CGPoint(x: 100, y: 40))
        begin(held)
        recognizer.reset()
        try expect(["begin:true", "end:false"], "Resetting a held chrome contact must end it")
    }
}

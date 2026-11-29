import SwiftUI
import UIKit

final class CanvasView: UIView {}

private final class SuppliedTouch: UITouch {
    let target: UIView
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
        let pen = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        recognizer.touchesBegan([pen], with: UIEvent())
        recognizer.touchesEnded([pen], with: UIEvent())
        try await settle(); recognizer.reset()
        try expect([], "A canvas lift must not refresh chrome")
        let cancelled = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        recognizer.touchesBegan([cancelled], with: UIEvent())
        recognizer.touchesCancelled([cancelled], with: UIEvent())
        try await settle(); recognizer.reset()
        try expect([], "A cancelled canvas contact must not refresh chrome")
        let header = SuppliedTouch(chrome, at: CGPoint(x: 100, y: 40))
        recognizer.touchesBegan([header], with: UIEvent())
        let lift = SuppliedTouch(canvas, at: CGPoint(x: 100, y: 100))
        recognizer.touchesBegan([lift], with: UIEvent())
        recognizer.touchesEnded([lift], with: UIEvent())
        try await settle()
        try expect(["begin:true"], "A canvas lift must keep a held chrome contact")
        header.point = CGPoint(x: 100, y: 360)
        recognizer.touchesEnded([header], with: UIEvent())
        try await settle(); recognizer.reset()
        try expect(["end:false"], "A chrome contact released over the canvas must end once")
        let held = SuppliedTouch(chrome, at: CGPoint(x: 100, y: 40))
        recognizer.touchesBegan([held], with: UIEvent())
        recognizer.reset()
        try expect(["begin:true", "end:false"], "Resetting a held chrome contact must end it")
    }
}

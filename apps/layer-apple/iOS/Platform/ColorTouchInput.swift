import UIKit

final class PanelTouchRecognizer: UIGestureRecognizer {
    typealias Contact = (String) -> Void
    private let begin: (UITouch) -> Contact?
    private let retire: () -> Void
    private let shared: ColorTouchSurface?
    private var contacts: [UITouch: Contact] = [:]
    private var claimed: Bool { shared?.claimed ?? (contacts.count >= 2 || state == .began || state == .changed) }

    init(shared: ColorTouchSurface? = nil, begin: @escaping (UITouch) -> Contact?, retire: @escaping () -> Void) {
        self.shared = shared; self.begin = begin; self.retire = retire
        super.init(target: nil, action: nil)
        allowedTouchTypes = [NSNumber(value: UITouch.TouchType.direct.rawValue)]
        cancelsTouchesInView = shared == nil; delaysTouchesBegan = false; delaysTouchesEnded = false
    }
    static func attach(_ current: PanelTouchRecognizer?, to view: UIView, surface: ColorTouchSurface?, retire: @escaping () -> Void) -> PanelTouchRecognizer? {
        guard current?.shared !== surface else { return current }
        current?.detach()
        guard let surface else { return nil }
        let recognizer = PanelTouchRecognizer(shared: surface, begin: { touch in
            let key = ObjectIdentifier(touch)
            guard !surface.tracks(key) else { return nil }
            return { phase in surface.contact(touch, phase: phase) }
        }, retire: {})
        surface.onClaim(view, retire: retire)
        view.addGestureRecognizer(recognizer)
        return recognizer
    }
    var sharesClaim: Bool { shared?.claimed == true }
    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) {
        for touch in touches where contacts[touch] == nil {
            guard let contact = begin(touch) else { continue }
            contacts[touch] = contact; contact("down")
        }
        if contacts.isEmpty { state = .failed }
        else if claimed && state == .possible { retire(); state = .began }
    }
    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) {
        for touch in touches { contacts[touch]?("move") }
        if state == .began || state == .changed { state = .changed }
    }
    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { finish(touches, phase: "up") }
    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) {
        if shared == nil { finishAll(); state = .cancelled } else { finish(touches, phase: "cancel") }
    }
    private func finish(_ touches: Set<UITouch>, phase: String) {
        for touch in touches { contacts.removeValue(forKey: touch)?(phase) }
        guard contacts.isEmpty else { return }
        let recognized = state == .began || state == .changed
        state = recognized ? (phase == "cancel" ? .cancelled : .ended) : .failed
    }
    private func finishAll() {
        let remaining = contacts
        contacts.removeAll()
        for contact in remaining.values { contact("cancel") }
    }
    func detach() {
        finishAll()
        if let view { shared?.remove(view); view.removeGestureRecognizer(self) }
    }
    override func reset() { finishAll(); super.reset() }
    override func canPrevent(_ other: UIGestureRecognizer) -> Bool { claimed }
    override func canBePrevented(by other: UIGestureRecognizer) -> Bool { shared == nil && !claimed }
}

extension ColorTouchSurface {
    func contact(_ touch: UITouch, phase: String) {
        let point = touch.location(in: nil), scale = touch.window?.screen.scale ?? 1
        contact(ObjectIdentifier(touch), phase: phase, position: CGPoint(x: point.x * scale, y: point.y * scale), timestamp: touch.timestamp)
    }
}

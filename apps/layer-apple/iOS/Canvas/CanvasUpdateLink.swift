import UIKit

@available(iOS 18.0, *)
@MainActor final class CanvasUpdateLink {
    private static let immediatePresentationExpected: UInt64 = 4, lowLatencyPhasesPerformed: UInt64 = 8
    private let link: UIUpdateLink
    private let frames: CanvasFrameDriver
    private let refresh: TimeInterval
    private let prepare: () -> Void
    private var lowLatencyPerformed = false
    private var tick: FrameTick?

    init(view: UIView, range: CAFrameRateRange, frames: CanvasFrameDriver, prepare: @escaping () -> Void) {
        link = UIUpdateLink(view: view)
        self.frames = frames; self.prepare = prepare
        refresh = 1 / TimeInterval(range.maximum)
        link.preferredFrameRateRange = range
        link.wantsLowLatencyEventDispatch = true
        link.wantsImmediatePresentation = true
        link.addAction(to: .afterEventDispatch) { [weak self] _, info in self?.afterEventDispatch(info) }
        link.addAction(to: .afterLowLatencyEventDispatch) { [weak self] _, _ in self?.lowLatencyPerformed = true }
        link.addAction(to: .afterUpdateComplete) { [weak self] _, info in self?.afterUpdateComplete(info) }
        link.requiresContinuousUpdates = true
        link.isEnabled = true
    }
    var paused: Bool {
        get { !link.requiresContinuousUpdates }
        set { link.requiresContinuousUpdates = !newValue }
    }
    func stop() {
        link.isEnabled = false
        record()
    }
    private func afterEventDispatch(_ info: UIUpdateInfo) {
        guard !paused else { return }
        prepare()
        guard var admitted = frames.admit(target: info.completionDeadlineTime, refresh: refresh) else { return }
        admitted.estimatedPresentation = FrameTrace.timestamp(info.estimatedPresentationTime * 1_000_000_000)
        admitted.completionDeadline = FrameTrace.timestamp(info.completionDeadlineTime * 1_000_000_000)
        tick = admitted
    }
    private func afterUpdateComplete(_ info: UIUpdateInfo) {
        tick?.flags = (info.isImmediatePresentationExpected ? Self.immediatePresentationExpected : 0)
            | (lowLatencyPerformed ? Self.lowLatencyPhasesPerformed : 0)
        lowLatencyPerformed = false
        record()
    }
    private func record() {
        if let tick { frames.observe(tick) }
        tick = nil
    }
}

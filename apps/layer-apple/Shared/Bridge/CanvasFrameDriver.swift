import Foundation
import QuartzCore

struct FrameTick {
    var now: UInt64, target: UInt64, refresh: UInt64?, denial: UInt64
    var estimatedPresentation: UInt64 = 0, completionDeadline: UInt64 = 0, flags: UInt64 = 0
    var admitted: Bool { denial == 0 }
}

/// Shared frame admission for UIKit and AppKit. Platform views own display links;
/// the serial native owner executes work. A completion is submission, not display.
@MainActor final class CanvasFrameDriver {
    private weak var store: EditorStore?
    private var generation: UInt64 = 0
    private var surfaceGeneration: UInt64 = 0
    private var pending = false
    private var active = false
    private var paused = true
    private var timer: DispatchWorkItem?
    var canPresent: () -> Bool = { true }
    var setPaused: (Bool) -> Void = { _ in }
    var submittedViewport: () -> Void = {}

    init(store: EditorStore) { self.store = store }
    func activate() { surfaceGeneration &+= 1; resetSubmission(); active = true; wake() }
    func deactivate() {
        guard active else { return }
        active = false; generation &+= 1; surfaceGeneration &+= 1
        disarm(); resetSubmission(); pause(true)
    }
    private func resetSubmission() {
        let surface = surfaceGeneration
        // Attach/detach can happen inside native/SwiftUI layout. Publish outside
        // that pass, and never let an old surface reset its replacement.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.surfaceGeneration == surface else { return }
            if self.store?.canvasSubmitted == true { self.store?.canvasSubmitted = false }
        }
    }
    private func pause(_ requested: Bool) {
        let value = requested || !canPresent()
        if paused != value {
            store?.native?.observeActivity(active: !value)
            paused = value
            store?.native?.framePublication(active: !value)
        }
        setPaused(value)
    }
    func wake() { generation &+= 1; disarm(); if active { pause(false) } }
    private func disarm() { timer?.cancel(); timer = nil }
    private func arm(after milliseconds: Int) {
        disarm()
        let work = DispatchWorkItem { [weak self] in self?.wake() }
        timer = work
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(milliseconds), execute: work)
    }
    func tick(target: TimeInterval, refresh: TimeInterval? = nil) {
        if let tick = admit(target: target, refresh: refresh) { observe(tick) }
    }
    func observe(_ tick: FrameTick) { store?.native?.observeTick(tick) }
    func admit(target: TimeInterval, refresh: TimeInterval? = nil) -> FrameTick? {
        guard canPresent() else { pause(true); return nil }
        guard let native = store?.native else { return nil }
        let now = UInt64(CACurrentMediaTime() * 1_000_000_000)
        let tick = FrameTick(now: now, target: UInt64(max(0, target) * 1_000_000_000),
            refresh: refresh.map { UInt64(max(0, $0) * 1_000_000_000) }, denial: !active ? 1 : pending ? 2 : 0)
        guard tick.admitted else { return tick }
        pending = true
        store?.bubbles.tick(CACurrentMediaTime())
        let submittedGeneration = generation
        let submittedSurface = surfaceGeneration
        native.frame(now: now, target: tick.target, refresh: tick.refresh) { [weak self] delay, revision, costs in
            DispatchQueue.main.async {
                guard let self else { return }
                self.pending = false
                guard self.active else { return }
                if submittedSurface == self.surfaceGeneration {
                    self.store?.cameraRevision = revision
                    if costs[2] > 0 && self.store?.canvasSubmitted != true {
                        self.store?.canvasSubmitted = true
                        self.submittedViewport()
                    }
                }
                // A resize/input/wake during the queued frame must survive its
                // idle reply, including a surface detached and attached again.
                let settled = self.store?.bubbles.needsFrame != true && self.generation == submittedGeneration
                self.pause(settled && delay != 0)
                if settled, let delay, delay > 0 { self.arm(after: delay) }
            }
        }
        return tick
    }
}

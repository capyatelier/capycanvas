// Standalone checks against the actual shared frame driver. No UI automation.
import Foundation

@MainActor final class EditorStore {
    let native: NativeOwner? = NativeOwner()
    let bubbles = WorkspaceBubbles()
    var cameraRevision: UInt64 = 0
    var canvasSubmitted = false
}
@MainActor final class WorkspaceBubbles {
    var needsFrame = false
    var ticks: [TimeInterval] = []
    func tick(_ now: TimeInterval) { ticks.append(now) }
}
@MainActor final class NativeOwner {
    var ticks: [FrameTick] = []
    var admissions: [Bool] { ticks.map(\.admitted) }
    var denials: [UInt64] { ticks.map(\.denial) }
    var framePublicationActive = false
    func framePublication(active: Bool) { framePublicationActive = active }
    func observeTick(_ tick: FrameTick) { ticks.append(tick) }
    func observeActivity(active: Bool) {}
    var completions: [@Sendable (Int?, UInt64, [UInt64]) -> Void] = []
    var timings: [[UInt64?]] = []
    func frame(now: UInt64, target: UInt64, refresh: UInt64?,
        completion: @escaping @Sendable (Int?, UInt64, [UInt64]) -> Void) {
        timings.append([target, refresh])
        completions.append(completion)
    }
    func complete(delay: Int? = nil, revision: UInt64 = 1) {
        completions.removeFirst()(delay, revision, [1, 1, 1, 1, 1])
    }
}

@main struct FrameDriverChecks {
    @MainActor static func drainMainQueue() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
    }
    @MainActor static func main() async {
        let store = EditorStore(), driver = CanvasFrameDriver(store: EditorStore())
        // A driver must not retain an abandoned editor window.
        driver.activate(); driver.tick(target: 1)
        do {
            let store = EditorStore()
            let probe = CanvasFrameDriver(store: store)
            store.canvasSubmitted = true
            probe.deactivate()
            await drainMainQueue()
            assert(store.canvasSubmitted, "A never-active probe must not reset another view's submitted canvas")
        }

        let frames = CanvasFrameDriver(store: store)
        var paused = true, submissions = 0
        frames.setPaused = { paused = $0 }
        frames.submittedViewport = { submissions += 1 }
        assert(!store.native!.framePublicationActive, "Unattached canvases must publish without a display frame")
        frames.activate()
        assert(store.native!.framePublicationActive, "An active display link can publish motion on its next frame")
        frames.tick(target: 1); frames.tick(target: 2)
        assert(store.native!.completions.count == 1, "Only one frame may be queued")
        assert(store.native!.denials.suffix(2) == [0, 2])
        assert(store.bubbles.ticks.count == 1, "Rejected duplicate ticks must not advance bubble motion")
        frames.wake()
        store.native!.complete()
        await drainMainQueue()
        assert(!paused, "Input arriving during a frame must survive an idle reply")
        assert(store.canvasSubmitted && submissions == 1)

        frames.tick(target: 2.5)
        store.native!.complete(delay: 0)
        await drainMainQueue()
        assert(submissions == 1, "Canvas readiness must not publish accessibility changes on every frame")

        frames.tick(target: 3)
        frames.deactivate()
        assert(!store.native!.framePublicationActive, "Detaching must flush pending motion without another frame")
        store.native!.complete(revision: 2)
        await drainMainQueue()
        assert(paused && !store.canvasSubmitted, "Detached views must stay asleep")
        assert(store.cameraRevision == 1 && submissions == 1)

        frames.activate(); frames.tick(target: 4)
        frames.deactivate(); frames.activate()
        store.native!.complete(revision: 3)
        await drainMainQueue()
        assert(!paused && !store.canvasSubmitted, "Old submissions cannot reveal a replacement surface")
        assert(store.cameraRevision == 1 && submissions == 1)
        frames.tick(target: 5)
        store.native!.complete(revision: 4)
        await drainMainQueue()
        assert(paused && store.canvasSubmitted && submissions == 2)
        assert(store.cameraRevision == 4)
        var visible = false
        frames.canPresent = { visible }
        frames.wake(); frames.tick(target: 6)
        assert(!store.native!.framePublicationActive, "Occluded canvases must publish without a display frame")
        assert(paused && store.native!.completions.isEmpty, "Hidden wake and stale ticks must not submit frames")
        assert(store.canvasSubmitted && store.cameraRevision == 4 && submissions == 2,
            "Visibility changes must retain the submitted canvas and camera")

        visible = true; frames.wake(); frames.tick(target: 7)
        assert(!paused && store.native!.completions.count == 1, "Visible wake must resume frame admission")
        store.native!.complete(revision: 5)
        await drainMainQueue()
        assert(paused && store.canvasSubmitted && store.cameraRevision == 5 && submissions == 2)

        frames.wake(); frames.tick(target: 8)
        visible = false; frames.wake(); frames.tick(target: 9)
        assert(paused && store.native!.completions.count == 1, "Hiding must reject ticks while a frame is pending")
        store.native!.complete(delay: 0, revision: 6)
        await drainMainQueue()
        assert(paused && store.canvasSubmitted && store.cameraRevision == 6 && submissions == 2,
            "A pending completion cannot wake a hidden window or reset its canvas")

        visible = true; frames.wake(); frames.tick(target: 10)
        assert(!paused && store.native!.completions.count == 1)
        store.native!.complete(revision: 7)
        await drainMainQueue()
        assert(paused && store.cameraRevision == 7 && store.canvasSubmitted && submissions == 2)
        do {
            let store = EditorStore(), native = store.native!
            let frames = CanvasFrameDriver(store: store)
            var paused = true
            frames.setPaused = { paused = $0 }
            frames.activate()
            store.bubbles.needsFrame = true
            frames.tick(target: 11)
            native.complete()
            await drainMainQueue()
            assert(!paused && store.bubbles.ticks.count == 1,
                "Active bubble motion must keep the frame clock running after an idle canvas reply")
            frames.tick(target: 12)
            store.bubbles.needsFrame = false
            native.complete()
            await drainMainQueue()
            assert(paused && store.bubbles.ticks.count == 2 && native.completions.isEmpty,
                "Settled bubbles and an idle canvas must stop the frame clock")
        }
        do {
            let store = EditorStore(), native = store.native!
            let frames = CanvasFrameDriver(store: store)
            var sceneActive = true, paused = true
            frames.canPresent = { sceneActive }
            frames.setPaused = { paused = $0 }
            frames.activate()
            frames.tick(target: 11)
            sceneActive = false
            native.complete(delay: 0)
            await drainMainQueue()
            assert(!native.framePublicationActive, "Scene deactivation must flush pending motion without another tick")
            assert(paused && native.admissions == [true] && native.completions.isEmpty,
                "A pending completion must stay paused after scene deactivation without another tick")
            sceneActive = true
            frames.wake()
            assert(!paused, "Opening the scene gate must wake the paused display link")
            frames.tick(target: 12)
            assert(native.admissions == [true, true] && native.completions.count == 1,
                "The first real tick after scene activation must submit exactly one frame")
            native.complete()
            await drainMainQueue()
            assert(paused && store.canvasSubmitted && native.admissions == [true, true],
                "The resumed idle frame must preserve canvas readiness without free-running")
        }
        do {
            let store = EditorStore(), native = store.native!
            let frames = CanvasFrameDriver(store: store)
            var paused = true
            var pausedAt: ContinuousClock.Instant?
            var wokeAt: ContinuousClock.Instant?
            frames.setPaused = {
                paused = $0
                if $0 { pausedAt = .now } else if pausedAt != nil { wokeAt = .now }
            }
            frames.activate()
            frames.tick(target: 20)
            native.complete(delay: 120)
            await drainMainQueue()
            assert(paused && native.completions.isEmpty, "A future deadline must pause the display link instead of polling every refresh")
            let earliestWake = pausedAt!.advanced(by: .milliseconds(120))
            try? await Task.sleep(nanoseconds: 60_000_000)
            assert(native.admissions == [true] && (wokeAt.map { $0 >= earliestWake } ?? paused),
                "No frame may be admitted before the deadline")
            try? await Task.sleep(nanoseconds: 120_000_000)
            assert(!paused, "The deadline must wake the display link")
            frames.tick(target: 21)
            assert(native.admissions == [true, true] && native.completions.count == 1, "One frame runs at the deadline")
            native.complete()
            await drainMainQueue()
            assert(paused, "An idle reply after the deadline must pause the display link")

            frames.wake(); frames.tick(target: 22)
            native.complete(delay: 80)
            await drainMainQueue()
            assert(paused)
            frames.wake()
            assert(!paused, "Input must wake an armed deadline at once")
            frames.tick(target: 23)
            native.complete()
            await drainMainQueue()
            try? await Task.sleep(nanoseconds: 150_000_000)
            assert(paused && native.completions.isEmpty, "A superseded deadline must not wake the display link later")
        }
        do {
            let store = EditorStore(), native = store.native!
            let frames = CanvasFrameDriver(store: store)
            frames.activate()
            frames.tick(target: 30, refresh: 0.01)
            native.complete()
            await drainMainQueue()
            frames.tick(target: 31)
            assert(native.timings == [[30_000_000_000, 10_000_000], [31_000_000_000, nil]],
                "A frame must pass the link target and its refresh, or no refresh without one, so the owner aims at the glass")
            assert(native.ticks.map(\.target) == [30_000_000_000, 31_000_000_000] && native.ticks.map(\.refresh) == [10_000_000, nil],
                "Traced ticks must keep the link target and the refresh the owner aims with")
        }
        do {
            let store = EditorStore(), native = store.native!
            let frames = CanvasFrameDriver(store: store)
            frames.activate()
            let admitted = frames.admit(target: 40, refresh: 0.008)!
            let denied = frames.admit(target: 41, refresh: 0.008)!
            assert(native.ticks.isEmpty, "Admission alone must leave the tick for its frame clock to complete and record")
            assert(admitted.admitted && admitted.target == 40_000_000_000 && admitted.refresh == 8_000_000
                && native.timings == [[40_000_000_000, 8_000_000]])
            assert(denied.denial == 2 && native.completions.count == 1, "A clock-held tick still admits only one frame")
            var completed = admitted
            completed.estimatedPresentation = 7; completed.completionDeadline = 6; completed.flags = 12
            frames.observe(completed)
            assert(native.ticks.count == 1 && native.ticks[0].flags == 12 && native.ticks[0].estimatedPresentation == 7
                && native.ticks[0].completionDeadline == 6 && native.ticks[0].refresh == 8_000_000)
        }
        print("Shared frame-driver checks passed: admission, wake, detach, replacement, visibility, bubble motion, timed deadlines, presentation times and clock-completed ticks")
    }
}

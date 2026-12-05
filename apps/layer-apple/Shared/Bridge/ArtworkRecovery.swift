import SwiftUI
#if os(iOS)
import UIKit
#endif

@MainActor final class ArtworkRecovery: ObservableObject {
    private let savingSignal = SnapshotSignal()
    private var checkpointing = false { didSet { if checkpointing != oldValue { savingSignal.publish() } } }
    var saving: Bool { savingSignal.read(); return checkpointing }
    @Published private(set) var restoring = true
    @Published private(set) var error: String?
    @Published private(set) var restoreError: String?
    @Published private(set) var failedDrawings: [JSON] = []
    @Published private var dismissedError: String?
    private weak var store: EditorStore?
    private var scheduled: Task<Void, Never>?
    private var observed = ""
    private var durable = ""
    private var closed = false
    private var ending = false
    private var started = false
    private(set) var claiming = true
    private var claimed = false
    private var claimNotice: String?
    private var finalCheckpoint = false
    private var flushDeadline: Date?
    private var waiters: [(Bool) -> Void] = []
    var copy: JSON { store?.bootstrap["recovery"] ?? JSON() }
    var hasCurrentCopy: Bool { claimed && !restoring && !saving && observed == durable }
    var failure: String? { error ?? (claimed ? nil : restoreError ?? (claiming ? copy["restoring"].string : nil)) }
    var visibleError: String? {
        let message = error ?? restoreError
        return message == dismissedError ? nil : message
    }

    init(store: EditorStore) { self.store = store }
    func observe() {
        guard let store else { return }
        if !started {
            guard store.snapshot["canvas_ready"].bool, store.workspaces?.ready != false else { return }
            started = true
            guard store.native?.sessions != nil else {
                restoring = false; claiming = false; store.projectFiles.submitExternalOpen(); return
            }
            claim(adopt: Self.adoptsUnrestoredSessions)
            return
        }
        let tabs = store.snapshot.unobserved["document_tabs"], camera = store.camera.value
        let next = JSON(["stamps": tabs["session_stamps"].raw, "order": tabs["tabs"].array.map { $0["id"].raw },
            "active": tabs["selected"].raw, "camera": ["translation": camera["translation"].raw,
                "zoom": camera["zoom"].raw, "rotation": camera["rotation"].raw, "flipped": camera["flipped"].raw]]).stableKey
        guard next != observed else { return }
        observed = next
        schedule()
    }
    private func claim(adopt: Bool) {
        guard let store, let native = store.native, let sessions = native.sessions else { return }
        restoring = true; claiming = true
        native.claimSession(sessions: sessions, scene: store.sessionIdentity, adopt: adopt) { [weak self] failure, claimed in
            DispatchQueue.main.async {
                guard let self else { return }
                self.claiming = false
                self.claimed = claimed
                self.claimNotice = failure
                self.present([], failure: failure)
                self.store?.projectFiles.submitExternalOpen()
                self.store?.wake?()
                if claimed { self.schedule(); self.restoreNext() } else { self.restoring = false }
            }
        }
    }
    private func restoreNext() {
        guard !closed, !ending, let native = store?.native else { restoring = false; return }
        restoring = true
        native.restoreDrawing { [weak self] failure, choices in DispatchQueue.main.async {
            guard let self else { return }
            guard let choices else { self.restoreNext(); return }
            self.restoring = false
            self.present(choices, failure: failure)
            self.store?.wake?()
        } }
    }
    private func present(_ choices: [JSON], failure: String? = nil) {
        failedDrawings = choices
        dismissedError = nil
        restoreError = failure ?? (choices.isEmpty ? claimNotice : choices.map { $0["error"].string }.joined(separator: "\n\n"))
    }
    private func schedule() {
        guard !closed, claimed, scheduled == nil, !saving, store?.native?.sessions != nil else { return }
        scheduled = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(capy_session_checkpoint_interval_ms())) } catch { return }
            guard let self else { return }
            self.scheduled = nil
            self.write()
        }
    }
    private func finish(_ failure: String?, accepted: Bool = false, closing: Bool = false) {
        checkpointing = false
        if error != failure { dismissedError = nil; error = failure }
        let pending = !closing && store?.native?.sessions != nil && (observed != durable || finalCheckpoint)
        if (failure == nil || accepted) && !waiters.isEmpty && pending {
            if Date() < (flushDeadline ?? .distantFuture) { write(); return }
            error = store?.catalog["document_delivery_copy"]["change_in_progress"].string ?? ""
        }
        let callbacks = waiters; waiters.removeAll()
        flushDeadline = nil
        callbacks.forEach { $0((error == nil || accepted) && !pending) }
        if !closing && (failure == nil || accepted) && observed != durable { schedule() }
    }
    private func write(exclusion: UInt64 = 0, discard: String? = nil, cleanExit: Bool = false) {
        guard !saving else { return }
        guard let native = store?.native, native.sessions != nil else { finish(nil); return }
        guard claimed else { finish(restoreError ?? copy["restoring"].string); return }
        checkpointing = true
        let cleanExit = cleanExit || finalCheckpoint
        finalCheckpoint = false
        let captured = observed, closing = exclusion != 0 || discard != nil
        native.checkpointSession(exclusion: exclusion, discard: discard, cleanExit: cleanExit, waits: !waiters.isEmpty) { [self] failure, committed in DispatchQueue.main.async { [self] in
            if committed { durable = captured }
            finish(failure, accepted: committed, closing: closing)
        } }
    }
    func checkpoint() {
        scheduled?.cancel(); scheduled = nil
        if !closed && claimed && !saving { write() }
    }
    func flush(cleanExit: Bool = false, _ completion: @escaping (Bool) -> Void) {
        scheduled?.cancel(); scheduled = nil
        if closed && !saving { completion(error == nil); return }
        guard claimed else { completion(store?.native?.sessions == nil); return }
        waiters.append { [self] saved in completion(saved); withExtendedLifetime(self) {} }
        finalCheckpoint = finalCheckpoint || cleanExit
        ending = ending || cleanExit
        flushDeadline = Date().addingTimeInterval(10)
        if saving { return }
        write(cleanExit: cleanExit)
    }
    func removeDrawing(_ id: UInt64, completion: @escaping (Bool) -> Void) { remove(exclusion: id, completion: completion) }
    private func remove(exclusion: UInt64 = 0, discard: String? = nil, completion: @escaping (Bool) -> Void) {
        scheduled?.cancel(); scheduled = nil
        if saving { flush { [self] saved in if saved { remove(exclusion: exclusion, discard: discard, completion: completion) } else { completion(false) } }; return }
        waiters.append(completion)
        write(exclusion: exclusion, discard: discard)
    }
    func discard(_ key: String) {
        guard !restoring, !saving, failedDrawings.contains(where: { $0["key"].string == key }) else { return }
        remove(discard: key) { [self] committed in
            guard committed else { return }
            present(failedDrawings.filter { $0["key"].string != key })
            schedule()
        }
    }
    func close(_ completion: @escaping (Bool) -> Void = { _ in }) {
        flush(cleanExit: true) { [self] saved in
            if saved { closed = true; scheduled?.cancel(); scheduled = nil }
            completion(saved)
        }
    }
    func retire(_ completion: @escaping (Bool) -> Void) {
        scheduled?.cancel(); scheduled = nil
        if saving { flush { [self] saved in if saved { retire(completion) } else { completion(false) } }; return }
        closed = true
        waiters.append(completion)
        write(exclusion: UInt64.max, cleanExit: true)
    }
    func resume() {
        closed = false; ending = false; durable = ""; schedule()
        if claimed && !restoring { restoreNext() }
    }
    /// A scene the system still holds may reconnect to its own session.
    private static var adoptsUnrestoredSessions: Bool {
        #if os(iOS)
        return UIApplication.shared.openSessions.allSatisfy { $0.scene != nil }
        #else
        return true
        #endif
    }
    func retry(_ keys: [String]? = nil) {
        guard !restoring, !saving else { return }
        dismissedError = nil
        guard restoreError != nil, let native = store?.native, native.sessions != nil else { flush { _ in }; return }
        guard claimed else { claim(adopt: false); return }
        claimNotice = nil
        native.chooseRestore(keys ?? failedDrawings.map { $0["key"].string }, later: false)
        restoreNext()
    }
    func later(_ keys: [String]? = nil) {
        guard error == nil, !failedDrawings.isEmpty else { dismissedError = error ?? restoreError; return }
        let keys = keys ?? failedDrawings.map { $0["key"].string }
        store?.native?.chooseRestore(keys, later: true)
        let remaining = failedDrawings.filter { !keys.contains($0["key"].string) }
        if remaining.isEmpty { dismissedError = restoreError } else { present(remaining) }
    }
}

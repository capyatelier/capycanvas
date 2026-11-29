import SwiftUI

/// Retain a native contact independently of the SwiftUI source's lifetime.
/// WorkspacePresentation still submits all moves and drops through shared Rust.
@MainActor final class WorkspaceReorderInteraction: ObservableObject, NativeReorderModel {
    let contact = ReorderContact()
    var viewport = CGRect.zero
    @Published private(set) var menu = JSON()
    private var menuPoint = CGPoint.zero
    private var menuSource: String?
    private var menuTarget: String?
    private var phoneMenuLayout: String?
    private var request = UUID()
    let popup = UUID()
    private weak var workspace: WorkspacePresentation?
    private weak var store: EditorStore?
    lazy var phone = PhoneBarInput(enabled: { [weak self] in self?.enabled == true }, action: { [weak self] action in
        self?.store?.dispatch(["type": "phone", "action": action.raw])
    }, menu: { [weak self] target, point in self?.phoneContext(target, at: point) },
        dismissMenu: { [weak self] in if self?.phoneMenuLayout != nil { self?.closeMenu() } })
    init(workspace: WorkspacePresentation, store: EditorStore?) {
        self.workspace = workspace; self.store = store
    }
    var edgeReach: EdgeReachCoordinator? { store?.edgeReach }
    var bubbleInput: BubbleInteraction? { store?.bubbles.input }
    func relinquishToBubble() { contact.transfer(); closeMenu(); workspace?.refreshChrome() }
    var enabled: Bool {
        guard let store else { return false }
        return store.failure == nil && store.workspaces?.presented != true
            && workspace?.hasPopover(excluding: popup) != true
            && ["picker", "toolbar_prompt", "toolbar_manager", "preferences"].allSatisfy { store.snapshot[$0].isNull }
            && store.state["customization"]["control"].isNull
    }
    var menuAnchor: CGRect {
        return CGRect(origin: menuPoint, size: CGSize(width: 1, height: 1))
    }
    func validate() {
        updatePhone()
        if !enabled { phone.cancel() }
        if let phoneMenuLayout, phoneMenuLayout != phone.layout.stableKey { closeMenu() }
        if contact.target != nil { _ = contact.validate() }
        if let menuSource, !enabled || workspace?.sourceInstances[menuSource]?.context != menuTarget { closeMenu() }
    }
    func updatePhone() {
        phone.update(layout: store?.snapshot["layout"]["phone"] ?? JSON(),
            tiles: store?.state["workspace"]["layout"]["phone"] ?? JSON([]))
    }
    func phoneContext(_ target: JSON, at point: CGPoint) {
        guard !phone.layout.isNull else { return }
        present(target, at: point, phoneLayout: phone.layout.stableKey)
    }
    func showChoices(_ model: JSON, for context: JSON) {
        guard let bounds = workspace?.sourceInstances.values.first(where: { $0.context == context.stableKey })?.bounds else { return }
        present(model, at: CGPoint(x: bounds.midX, y: bounds.maxY))
    }
    private func present(_ target: JSON, at point: CGPoint, phoneLayout: String? = nil) {
        guard enabled, let store else { return }
        let generation = UUID(); request = generation
        menuSource = nil; menuTarget = nil; menuPoint = point
        phoneMenuLayout = phoneLayout
        store.query(["type": "context", "target": target.raw]) { [weak self] result in
            guard let self, request == generation, enabled,
                phoneLayout == nil || phoneLayout == phone.layout.stableKey else { return }
            menu = result
        }
    }
    func beginContact(at point: CGPoint) {
        if menu.isNull || !enabled || !viewport.contains(point) { closeMenu() }
    }
    func source(at point: CGPoint) -> ReorderTarget? {
        // A new contact belongs to the menu or its dismissal backdrop. In
        // particular, a Pencil dismissal must never fall through into paint.
        let open = !menu.isNull
        beginContact(at: point)
        guard !open, enabled, viewport.contains(point),
              let workspace, let (id, source) = workspace.hitSource(at: point), source.surface != .control,
              let item = try? JSON.decode(source.item) else { return nil }
        let select = tabSelection(item: item, at: point, workspace: workspace, store: store)
        return ReorderTarget(id: id, surface: source.surface, canDrag: source.canDrag,
            valid: { [weak self, weak workspace] dragging in
                guard let self, let workspace, self.enabled else { return false }
                if dragging { return workspace.contains(item) }
                guard let current = workspace.sourceInstances[id] else { return false }
                return current.item == source.item && current.surface == source.surface && !current.bounds.isEmpty
            },
            openContext: { [weak self] in self?.showMenu(source.context, source: id, at: point) },
            closeContext: { [weak self] in self?.closeMenu() },
            press: select,
            begin: { [weak workspace] in workspace?.start(item, point: $0) },
            move: { [weak workspace] in workspace?.move(item, point: $0) },
            finish: { [weak workspace] in workspace?.move(item, point: $0, released: true) },
            cancel: { [weak workspace] in workspace?.cancel(item) })
    }
    func isDividerHandle(at point: CGPoint) -> Bool {
        guard enabled, viewport.contains(point), menu.isNull, bubbleInput?.hit(point) != true,
              let (_, source) = workspace?.hitSource(at: point), source.surface == .handle,
              let item = try? JSON.decode(source.item) else { return false }
        return item["type"].string == "drag_divider"
    }
    func edgeReachSource(at point: CGPoint, device: ReorderDevice) -> EdgeReachSource? {
        guard enabled, viewport.contains(point), menu.isNull,
              let workspace, let (_, source) = workspace.hitSource(at: point) else { return nil }
        let item = try? JSON.decode(source.item)
        let contact: EdgeReachContact
        switch source.surface {
        case .handle: contact = .pickup
        case .tile:
            switch item?["kind"].string {
            case "panel": contact = source.canDrag ? .pickup : .free
            case "column": contact = .free
            default: contact = .input
            }
        case .headerEditor: contact = .pickup
        case .control: contact = source.controlContainer ? .free : .input
        case .row, .swatch, .titleBar: contact = .input
        }
        let select = item.flatMap { tabSelection(item: $0, at: point, workspace: workspace, store: store) }
        return EdgeReachSource(contact: contact, select: select, containsControls: source.controlContainer)
    }
    private func tabSelection(item: JSON, at point: CGPoint, workspace: WorkspacePresentation?, store: EditorStore?) -> (() -> Void)? {
        guard item["kind"].string == "panel", let workspace, let store else { return nil }
        let groups = store.snapshot["layout"]["groups"].array
            + store.state["customization"]["column_drawers"].array.map { $0["tabs"].replacing("id", with: $0["tabs"]["group"]) }
        guard let tab = workspace.tabs.first(where: { tab in
            tab["bounds"].rect.contains(point) && groups.contains {
                $0["id"].uint == tab["group"].uint && $0["panels"][Int(tab["index"].uint)].string == item["panel"].string
            }
        }) else { return nil }
        let group = tab["group"], panel = item["panel"]
        return { [weak store] in
            store?.dispatch(["type": "select_panel_tab", "group": group.raw, "panel": panel.raw])
        }
    }
    func acceptsContext(at point: CGPoint) -> Bool {
        updatePhone()
        return enabled && viewport.contains(point) && menu.isNull
            && (phone.contextTarget(at: point) != nil
            || workspace?.hitSource(at: point)?.1.context != nil)
    }
    func context(at point: CGPoint) {
        guard acceptsContext(at: point) else { return }
        if let target = phone.contextTarget(at: point) { phoneContext(target, at: point); return }
        guard let (id, source) = workspace?.hitSource(at: point) else { return }
        showMenu(source.context, source: id, at: point)
    }
    func showMenu(_ target: String?, source: String, at point: CGPoint) {
        guard enabled, let target, let target = try? JSON.decode(target), let store else { return }
        let generation = UUID(); request = generation
        menuSource = source; menuTarget = target.stableKey; menuPoint = point
        store.query(["type": "context", "target": target.raw]) { [weak self] result in
            guard let self, request == generation, enabled,
                  workspace?.sourceInstances[source] != nil else { return }
            menu = result
        }
    }
    func closeMenu() {
        request = UUID(); menuSource = nil; menuTarget = nil; phoneMenuLayout = nil
        if !menu.isNull { menu = JSON() }
    }
    func recognizeHold() { contact.recognizeHold(); workspace?.refreshChrome() }
    func cancelReorder() { phone.cancel(); contact.cancel(); closeMenu(); workspace?.refreshChrome() }
    func cancel() { cancelReorder(); bubbleInput?.cancel() }
}

struct WorkspaceContactMenu: View {
    @ObservedObject var interaction: WorkspaceReorderInteraction
    @ObservedObject var store: EditorStore
    var body: some View {
        let anchor = interaction.menuAnchor
        Color.clear.frame(width: anchor.width, height: anchor.height)
            .editorPopover(isPresented: Binding(get: { !interaction.menu.isNull }, set: {
                if !$0 { interaction.closeMenu() }
            }), placement: .below, owner: interaction.popup) {
                WorkspaceMenu(store: store, menu: interaction.menu) { interaction.closeMenu() }
            }
            .offset(x: anchor.minX, y: anchor.minY).allowsHitTesting(false)
    }
}

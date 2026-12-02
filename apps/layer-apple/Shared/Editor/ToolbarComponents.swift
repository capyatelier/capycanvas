import SwiftUI
#if canImport(AppKit)
import AppKit
#else
import UIKit
#endif

struct ToolbarComponentView: View {
    @ObservedObject var store: EditorStore
    let panel: JSON
    let tile: JSON
    let size: CGSize
    let vertical: Bool
    var phone = JSON()
    var body: some View {
        Group {
            if tile["control"]["kind"].string == "tool_options" {
                ToolOptionsComponent(store: store, panel: panel, tile: tile, size: size, vertical: vertical)
            } else {
                BrushSliderComponent(store: store, panel: panel, tile: tile, size: size, vertical: vertical, phone: phone)
            }
        }.id(tile["component"]["context"].stableKey)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("toolbar-component-\(tile["id"].uint)")
    }
}

private func toolbarItem(_ panel: JSON, _ tile: JSON) -> JSON {
    JSON(["kind": "tile", "panel": panel["id"].raw, "tile": tile["id"].raw])
}

extension EditorStore {
    func toolbarEdit(_ component: JSON, _ action: Any, moving: Bool = false, completion: @escaping @MainActor (String?) -> Void = { _ in }) {
        edit(["type": "toolbar_edit", "context": component["context"].raw, "action": action], moving: moving, completion: completion)
    }
}

func toolbarTextWidth(_ text: String, size: CGFloat, bold: Bool = false) -> CGFloat {
    #if canImport(AppKit)
    let font = NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
    #else
    let font = UIFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
    #endif
    return ceil((text as NSString).size(withAttributes: [.font: font]).width)
}

struct ToolbarSliderPresentation {
    static let paint = ToolbarUI.cached(["type": "slider_paint"])
    static func thumb(in bounds: CGRect, fill: Double, vertical: Bool, scale: CGFloat = 1) -> CGRect {
        let along: CGFloat = paint["thumb"][0].number * scale, across: CGFloat = paint["thumb"][1].number * scale
        return vertical
            ? CGRect(x: bounds.midX - across / 2, y: bounds.minY + (bounds.height - along) * (1 - fill), width: across, height: along)
            : CGRect(x: bounds.minX + (bounds.width - along) * fill, y: bounds.midY - across / 2, width: along, height: across)
    }
    let layout: JSON
    let scale: CGFloat
    let endInset: CGFloat
    var thumbLength: CGFloat { Self.paint["thumb"][0].number * scale }
    func travel(_ length: CGFloat) -> CGFloat { max(0, length - 2 * endInset - thumbLength) }
    init(size: CGSize, vertical: Bool, style: JSON, sliderStyle: JSON, phone: Bool, language: String) {
        scale = phone ? ToolbarUI.cached(["type": "slider_scale", "cross": vertical ? size.width : size.height]).number : 1
        endInset = phone ? 0 : Self.paint["inset"].number
        layout = ToolbarUI.cached(["type": "slider_layout", "width": size.width, "height": size.height,
            "axis": vertical ? "vertical" : "horizontal", "style": style.raw,
            "slider_style": sliderStyle.raw, "grip": !phone], language: language)
    }
}

private struct BrushSliderComponent: View {
    @ObservedObject var store: EditorStore
    let panel: JSON
    let tile: JSON
    let size: CGSize
    let vertical: Bool
    var phone = JSON()
    @StateObject private var session = SliderPreviewSession()
    @State private var frame = CGRect.zero
    @State private var dragValue: Double?
    private var model: JSON { tile["component"] }
    private var field: JSON { model["numeric"] }
    private var spec: JSON {
        field.isNull ? ToolbarUI.cached(["type": "slider_spec", "control": tile["control"].raw], language: store.interfaceLanguage) : field["numeric"]
    }
    private var value: Double { dragValue ?? (field.isNull ? spec["min"].number : field["value"].number) }
    private var label: String { field.isNull ? tile["label"].string : field["label"].string }
    private var setting: String {
        field.isNull ? (tile["control"]["kind"].string == "brush_size_slider" ? "size" : "strength") : field["id"].string
    }
    private var presentation: ToolbarSliderPresentation {
        ToolbarSliderPresentation(size: size, vertical: vertical, style: panel["tile_style"],
            sliderStyle: tile["slider_style"], phone: !phone.isNull, language: store.interfaceLanguage)
    }
    var body: some View {
        let item = toolbarItem(panel, tile)
        let presentation = presentation
        let layout = presentation.layout
        let shown = ToolbarUI.formatted(spec, value: value, language: store.interfaceLanguage)
        let marks = model["bookmarks"].array
        ZStack(alignment: .topLeading) {
            Button {
                guard !store.workspace.input.contact.consumeClick() else { return }
                openPreview()
            } label: {
                if layout["show_value"].bool {
                    SliderValueReadout(readout: ToolbarUI.resolve(["type": "slider_readout", "style": panel["tile_style"].raw,
                        "axis": vertical ? "vertical" : "horizontal", "control": spec.raw, "value": value], language: store.interfaceLanguage),
                        title: ToolbarUI.cached(["type": "style", "style": panel["tile_style"].raw], language: store.interfaceLanguage)["labeled"].bool ? model["value_label"].string : nil,
                        enabled: !field.isNull, textSize: store.catalog["text_size_pt"].number * 4 / 3,
                        identity: tile["id"].uint)
                } else { Color.clear.contentShape(Rectangle()) }
            }
                .buttonStyle(.plain).disabled(field.isNull)
                .accessibilityLabel(label).help(label)
                .accessibilityIdentifier("slider-cap-\(tile["id"].uint)")
                .modifier(WorkspaceDrag(workspace: store.workspace, item: item, surface: .tile, context: item))
                .placed(layout["cap"])
            ToolbarSliderTrack(identity: model["context"].stableKey + phone.stableKey, fill: shown["fill"].number, marks: marks,
                opacity: tile["control"]["kind"].string != "brush_size_slider", vertical: vertical,
                enabled: !field.isNull, label: label, valueText: shown["text"].string,
                palette: EditorPalette(source: store.state["palette"]), band: frame,
                viewport: store.snapshot["layout"]["viewport"], stretchDistance: phone.isNull ? layout["stretch_distance"].number
                    : PhoneUI.resolve(["kind": "slider_stretch_distance", "layout": phone.raw]).number,
                language: store.interfaceLanguage, presentation: presentation,
                contact: { down, moved in
                    if down { openPreview() } else if moved { session.close(store.workspace.sliderPreview) }
                }, change: pick, step: step, phase: { phase in
                    if phase == "down" {
                        if !phone.isNull { store.dispatch(["type": "phone", "action": ["kind": "slider", "control": tile["control"].raw, "phase": phase]]) }
                    } else if !phone.isNull {
                        store.dispatch(["type": "phone", "action": ["kind": "slider", "control": tile["control"].raw, "phase": phase]]) { _ in dragValue = nil }
                    } else if let dragValue {
                        store.toolbarEdit(model, ["type": "set_tool_setting", "id": setting, "value": dragValue]) { _ in self.dragValue = nil }
                    }
                })
                .modifier(WorkspaceDrag(workspace: store.workspace, item: item, surface: .control, context: item, canDrag: false))
                .accessibilityIdentifier("component-slider-\(tile["id"].uint)")
                .placed(layout["track"])
        }
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("editor-workspace")) } action: { next in
            if next.size != frame.size { session.close(store.workspace.sliderPreview) }
            frame = next; refreshPreview()
        }
        .onChange(of: JSON([value, marks.map(\.raw)]).stableKey) { _, _ in refreshPreview() }
        .onChange(of: session.knownRequest) { _, _ in refreshPreview() }
        .onChange(of: session.viewScale) { _, _ in refreshPreview() }
        .onDisappear { session.close(store.workspace.sliderPreview) }
    }
    private func pick(_ fill: Double, _ snap: Bool, _ travel: Double) {
        guard !field.isNull else { return }
        let next: Double
        if snap {
            next = ToolbarUI.resolve(["type": "slider_bookmark_value", "control": tile["control"].raw,
                "values": model["bookmarks"].array.map { $0["value"].number }, "position": fill, "travel": travel], language: store.interfaceLanguage).number
        } else {
            guard let resolved = try? store.resolveNumber(spec, value: value, operation: ["type": "position", "position": fill]) else { return }
            next = resolved["value"].number
        }
        dragValue = next
        store.toolbarEdit(model, ["type": "set_tool_setting", "id": setting, "value": next], moving: !snap)
    }
    private func step(_ direction: Int) {
        guard !field.isNull,
              let resolved = try? store.resolveNumber(spec, value: value, operation: ["type": "step", "steps": direction]) else { return }
        store.toolbarEdit(model, ["type": "set_tool_setting", "id": setting, "value": resolved["value"].number])
    }
    private func openPreview() {
        guard !field.isNull else { return }
        let context = model["context"]
        session.close(store.workspace.sliderPreview)
        session.stamp = nil; session.knownRequest = nil; session.open = true
        let request = UUID(); session.request = request
        session.task = Task { @MainActor in
            while !Task.isCancelled && session.open && session.request == request {
                let reply: NativeBrushStamp? = await withCheckedContinuation { continuation in
                    store.toolbarStamp(context, knownRequest: session.knownRequest) { continuation.resume(returning: $0) }
                }
                guard !Task.isCancelled && session.request == request else { return }
                if let scale = reply?.metadata["view_scale"].number, scale != session.viewScale { session.viewScale = scale }
                if let reply, reply.count > 0 {
                    let image = await Task.detached(priority: .utility) { SliderStampImage(image: reply.image()) }.value.image
                    guard !Task.isCancelled && session.request == request else { return }
                    if let image {
                        session.stamp = (image, reply.metadata["extent"].number)
                        session.knownRequest = reply.metadata["request_id"].uint
                    }
                }
                try? await Task.sleep(for: .milliseconds(16))
            }
        }
    }
    private func refreshPreview() {
        guard session.open, let stamp = session.stamp else { return }
        let geometry = ToolbarUI.resolve(["type": "slider_preview", "control": tile["control"].raw, "style": panel["tile_style"].raw,
            "value": value, "length": max(size.width, size.height), "extent": stamp.extent, "view_scale": session.viewScale], language: store.interfaceLanguage)
        guard geometry["error"].isNull else { return }
        let presentation = presentation
        let track = presentation.layout["track"].rect
            .insetBy(dx: vertical ? 0 : presentation.endInset, dy: vertical ? presentation.endInset : 0)
            .offsetBy(dx: frame.minX, dy: frame.minY)
        let handle = ToolbarSliderPresentation.thumb(in: track,
            fill: ToolbarUI.formatted(spec, value: value, language: store.interfaceLanguage)["fill"].number,
            vertical: vertical, scale: presentation.scale)
        let control = tile["control"].raw, model = model, store = store
        store.workspace.sliderPreview.show(.init(owner: session.id, anchor: frame, handle: handle, vertical: vertical,
            image: stamp.image, geometry: geometry,
            selected: model["bookmarks"].array.contains { $0["selected"].bool },
            bookmark: { store.toolbarEdit(model, ["type": "toggle_slider_bookmark", "control": control]) },
            dismissed: { [weak session] in session?.open = false }))
    }
}

private struct SliderValueReadout: View {
    let readout: JSON
    let title: String?
    let enabled: Bool
    let textSize: CGFloat
    let identity: UInt64
    private func measureText(_ text: String, fontSize: CGFloat) -> CGSize {
        #if canImport(AppKit)
        let font = NSFont.monospacedDigitSystemFont(ofSize: fontSize, weight: .regular)
        let height = ceil(font.ascender - font.descender + font.leading)
        #else
        let font = UIFont.monospacedDigitSystemFont(ofSize: fontSize, weight: .regular)
        let height = ceil(font.lineHeight)
        #endif
        return CGSize(width: ceil((text as NSString).size(withAttributes: [.font: font]).width), height: height)
    }
    private func fittedSize(_ number: String, _ unit: String, width: CGFloat, height: CGFloat, stacked: Bool, gap: CGFloat) -> CGFloat {
        var size = textSize
        for _ in 0..<5 {
            let labels = [measureText(number, fontSize: size), measureText(unit, fontSize: size)]
            let across = stacked ? labels.map(\.width).max()! : labels.map(\.width).reduce(gap, +)
            let along = stacked ? labels.map(\.height).reduce(gap, +) : labels.map(\.height).max()!
            let scale = min(1, width / max(1, across), height / max(1, along))
            if scale >= 1 { break }
            size *= scale
        }
        return size
    }
    var body: some View {
        GeometryReader { geometry in
            let metrics = readout["metrics"]
            let gap = CGFloat(metrics["gap"].number), inset = CGFloat(metrics["inset"].number)
            let stacked = metrics["units_below"].bool
            let number = enabled ? readout["value"].string : "", unit = enabled ? readout["unit"].string : ""
            let width = max(1, geometry.size.width - 2 * inset)
            let titleHeight = title.map { measureText($0, fontSize: textSize * 0.75).height
                * min(2, max(1, ceil(toolbarTextWidth($0, size: textSize * 0.75) / width))) + gap } ?? 0
            let height = max(1, geometry.size.height - 2 * inset - titleHeight)
            let fontSize = fittedSize(number, unit, width: width, height: height, stacked: stacked, gap: gap)
            let flow = stacked ? AnyLayout(VStackLayout(spacing: gap)) : AnyLayout(HStackLayout(spacing: gap))
            VStack(spacing: gap) {
                if let title { Text(title).font(.system(size: textSize * 0.75)).opacity(0.65).lineLimit(2).multilineTextAlignment(.center) }
                flow {
                    Text(number).accessibilityIdentifier("slider-value-\(identity)")
                    Text(unit).opacity(0.65).accessibilityIdentifier("slider-unit-\(identity)")
                }.font(.system(size: fontSize)).monospacedDigit().fixedSize()
            }.frame(width: width, height: max(1, geometry.size.height - 2 * inset))
                .position(x: geometry.size.width / 2, y: geometry.size.height / 2)
        }.contentShape(Rectangle())
    }
}

struct SliderStampImage: @unchecked Sendable { let image: CGImage? }

@MainActor final class SliderPreviewSession: ObservableObject {
    let id = UUID()
    var open = false
    var request: UUID?
    @Published var knownRequest: UInt64?
    @Published var viewScale = 1.0
    var task: Task<Void, Never>?
    var stamp: (image: CGImage, extent: Double)?
    func close(_ preview: ToolbarSliderPreview) {
        request = nil; task?.cancel(); task = nil
        if open { open = false; preview.close(id) }
    }
}

private struct ToolbarSliderTrack: View {
    let identity: String
    let fill: Double
    let marks: [JSON]
    let opacity: Bool
    let vertical: Bool
    let enabled: Bool
    let label: String
    let valueText: String
    let palette: EditorPalette
    let band: CGRect
    let viewport: JSON
    let stretchDistance: Double
    let language: String
    let presentation: ToolbarSliderPresentation
    let contact: (_ down: Bool, _ moved: Bool) -> Void
    let change: (_ fill: Double, _ snap: Bool, _ travel: Double) -> Void
    let step: (Int) -> Void
    var phase: (String) -> Void = { _ in }
    @State private var origin: CGPoint?
    @State private var moved = false
    private var insets: EdgeInsets {
        vertical ? EdgeInsets(top: presentation.endInset, leading: 0, bottom: presentation.endInset, trailing: 0)
            : EdgeInsets(top: 0, leading: presentation.endInset, bottom: 0, trailing: presentation.endInset)
    }
    var body: some View {
        GeometryReader { geometry in
            let area = CGSize(width: max(0, geometry.size.width - insets.leading - insets.trailing),
                height: max(0, geometry.size.height - insets.top - insets.bottom))
            let track = geometry.frame(in: .named("editor-workspace"))
            ZStack {
                Canvas { context, _ in
                    var inset = context
                    inset.translateBy(x: insets.leading, y: insets.top)
                    inset.scaleBy(x: presentation.scale, y: presentation.scale)
                    draw(inset, CGSize(width: area.width / presentation.scale, height: area.height / presentation.scale))
                }.allowsHitTesting(false)
                ParameterInput(region: .rectangle, identity: identity, nudge: { phase, _, delta in
                    if phase == "down" || phase == "move" { step(Int(delta[0] + delta[1])) }
                }) { phase, _, point, _ in
                    let position = CGPoint(x: track.minX + point.x, y: track.minY + point.y)
                    switch phase {
                    case "down":
                        origin = position; moved = false
                        self.phase("down")
                        contact(true, false)
                        pick(position, track, snap: true)
                    case "move":
                        guard let origin, ToolbarUI.resolve(["type": "slider_dragging", "moved": moved,
                            "delta": [(position.x - origin.x) / presentation.scale, (position.y - origin.y) / presentation.scale]], language: language).bool else { return }
                        moved = true
                        pick(position, track, snap: false)
                    case "up", "cancel":
                        guard origin != nil else { return }
                        origin = nil; self.phase(phase); contact(false, phase == "cancel" || moved)
                    default: break
                    }
                }.disabled(!enabled).accessibilityHidden(true)
            }
        }
        .opacity(enabled ? 1 : 0.4)
        .accessibilityElement().accessibilityLabel(label).accessibilityValue(valueText)
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: step(1)
            case .decrement: step(-1)
            @unknown default: break
            }
        }
    }
    private func pick(_ point: CGPoint, _ track: CGRect, snap: Bool) {
        let half = presentation.thumbLength / 2
        let endpoints = vertical
            ? [track.maxY - insets.bottom - half, track.minY + insets.top + half]
            : [track.minX + insets.leading + half, track.maxX - insets.trailing - half]
        let length = presentation.travel(vertical ? track.height : track.width)
        guard length > 0 else { return }
        let fill = ToolbarUI.resolve(["type": "slider_stretch", "geometry": [
            "track": endpoints, "band": vertical ? [band.minX, band.maxX] : [band.minY, band.maxY],
            "extent": viewport[vertical ? 1 : 0].number, "transition": stretchDistance],
            "point": vertical ? [point.y, point.x] : [point.x, point.y]], language: language).number
        change(fill, snap, length)
    }
    private func draw(_ context: GraphicsContext, _ size: CGSize) {
        let text = palette["text"], paint = ToolbarSliderPresentation.paint
        let along: CGFloat = paint["thumb"][0].number
        let tip: CGFloat = paint["tip"][0].number, bend: CGFloat = paint["tip"][1].number
        let radius: CGFloat = paint["radius"].number
        let length = (vertical ? size.height : size.width) - along
        if length >= 4 {
            var track = context
            if vertical {
                track.translateBy(x: size.width / 2, y: size.height - along / 2); track.rotate(by: .degrees(-90))
            } else { track.translateBy(x: along / 2, y: size.height / 2) }
            let wide: CGFloat = paint["wide"].number, narrow: CGFloat = opacity ? wide : paint["narrow"].number
            var path = Path()
            path.move(to: CGPoint(x: 0, y: -narrow)); path.addLine(to: CGPoint(x: length - tip, y: -wide))
            path.addCurve(to: CGPoint(x: length - tip, y: wide), control1: CGPoint(x: length + bend, y: -wide), control2: CGPoint(x: length + bend, y: wide))
            path.addLine(to: CGPoint(x: 0, y: narrow))
            path.addCurve(to: CGPoint(x: 0, y: -narrow), control1: CGPoint(x: -tip, y: narrow), control2: CGPoint(x: -tip, y: -narrow))
            path.closeSubpath()
            track.clip(to: path)
            let bounds = CGRect(x: -tip, y: -wide, width: length + tip + bend, height: wide * 2)
            if opacity {
                track.fill(Path(bounds), with: .linearGradient(Gradient(colors: [text.opacity(0.06), text.opacity(0.28)]),
                    startPoint: .zero, endPoint: CGPoint(x: length, y: 0)))
            } else {
                track.fill(Path(bounds), with: .color(text.opacity(0.22)))
            }
        }
        let thumb = ToolbarSliderPresentation.thumb(in: CGRect(origin: .zero, size: size), fill: fill, vertical: vertical)
        context.fill(SquircleShape(radius).path(in: thumb), with: .color(palette["thumb"]))
        context.stroke(SquircleShape(radius - 0.5).path(in: thumb.insetBy(dx: 0.5, dy: 0.5)), with: .color(text.opacity(0.6)), lineWidth: 1)
        for mark in marks {
            let position = mark["selected"].bool ? fill : mark["fill"].number
            let center = vertical
                ? CGPoint(x: size.width / 2, y: along / 2 + (size.height - along) * (1 - position))
                : CGPoint(x: along / 2 + (size.width - along) * position, y: size.height / 2)
            let half: CGFloat = paint["mark"][0].number / 2
            var line = Path()
            if vertical {
                line.move(to: CGPoint(x: center.x - half, y: center.y)); line.addLine(to: CGPoint(x: center.x + half, y: center.y))
            } else {
                line.move(to: CGPoint(x: center.x, y: center.y - half)); line.addLine(to: CGPoint(x: center.x, y: center.y + half))
            }
            context.stroke(line, with: .color(mark["selected"].bool ? palette["panel"] : text), lineWidth: paint["mark"][1].number)
        }
    }
}

@MainActor final class ToolbarSliderPreview: ObservableObject {
    struct Content {
        let owner: UUID
        let anchor: CGRect
        let handle: CGRect
        let vertical: Bool
        let image: CGImage
        let geometry: JSON
        let selected: Bool
        let bookmark: () -> Void
        let dismissed: () -> Void
    }
    @Published private(set) var content: Content?
    var frame = CGRect.zero
    func show(_ next: Content) { content = next }
    func close(_ owner: UUID) { if content?.owner == owner { content = nil; frame = .zero } }
    func dismiss(outside point: CGPoint?) {
        guard let content else { return }
        if let point, frame.contains(point) || content.anchor.contains(point) { return }
        self.content = nil; frame = .zero; content.dismissed()
    }
}

struct ToolbarSliderPreviewOverlay: View {
    @Environment(\.capyNativeCopy) private var nativeCopy
    @ObservedObject var preview: ToolbarSliderPreview
    let palette: EditorPalette
    var body: some View {
        GeometryReader { viewport in
            if let content = preview.content {
                let side = content.geometry["side"].number
                let bounds = ToolbarUI.resolve(["type": "slider_placement", "handle": content.handle.json,
                    "strip": content.anchor.json, "viewport": CGRect(origin: .zero, size: viewport.size).json,
                    "axis": content.vertical ? "vertical" : "horizontal", "side": side])[1]
                let geometry = content.geometry, shape = SquircleShape(geometry["radius"].number)
                ZStack(alignment: .topLeading) {
                    Canvas { context, size in draw(context, size, content) }
                    Text(geometry["text"].string).lineLimit(1).fixedSize().accessibilityIdentifier("slider-preview-caption")
                        .frame(width: geometry["caption"]["width"].number, height: geometry["caption"]["height"].number, alignment: .leading)
                        .offset(x: geometry["caption"]["x"].number, y: geometry["caption"]["y"].number)
                    Button(action: content.bookmark) {
                        SharedIcon(name: content.selected ? "minus" : "plus", size: geometry["icon"].number)
                            .frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle())
                    }.buttonStyle(EditorControlButtonStyle(corner: .half))
                        .accessibilityLabel(nativeCopy["tool_controls"][content.selected ? "remove_bookmark" : "bookmark_value"].string)
                        .help(nativeCopy["tool_controls"][content.selected ? "remove_bookmark" : "bookmark_value"].string)
                        .accessibilityIdentifier("slider-bookmark")
                        .placed(geometry["bookmark"])
                }
                .frame(width: side, height: side)
                .background(palette["panel"], in: shape)
                .clipShape(shape)
                .shadow(color: .black.opacity(0.18), radius: 6, y: 2)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("editor-workspace")) } action: { preview.frame = $0 }
                .offset(x: bounds["x"].number, y: bounds["y"].number)
                .accessibilityElement(children: .contain).accessibilityIdentifier("brush-slider-preview")
            }
        }
    }
    private func draw(_ context: GraphicsContext, _ size: CGSize, _ content: Content) {
        let geometry = content.geometry
        let viewport = geometry["viewport"].rect, stamp = geometry["stamp"].rect
        var layer = context
        layer.clip(to: Path(viewport))
        layer.opacity = geometry["opacity"].number
        layer.clipToLayer { mask in mask.draw(Image(decorative: content.image, scale: 1), in: stamp) }
        layer.fill(Path(stamp), with: .color(palette["text"]))
        let fade = geometry["header_fade"].number
        if fade > 0 {
            context.fill(Path(CGRect(x: 0, y: 0, width: size.width, height: fade)), with: .linearGradient(
                Gradient(colors: [palette["panel"].opacity(geometry["header_fade_opacity"].number), palette["panel"].opacity(0)]),
                startPoint: .zero, endPoint: CGPoint(x: 0, y: fade)))
        }
    }
    typealias Content = ToolbarSliderPreview.Content
}

private struct ToolOptionsComponent: View {
    @ObservedObject var store: EditorStore
    let panel: JSON
    let tile: JSON
    let size: CGSize
    let vertical: Bool
    private var model: JSON { tile["component"] }
    private var preferences: JSON { tile["control"]["style"] }
    private var textSize: CGFloat { store.catalog["text_size_pt"].number * 4 / 3 }
    var body: some View {
        let item = toolbarItem(panel, tile)
        let style = ToolbarUI.cached(["type": "style", "style": panel["tile_style"].raw], language: store.interfaceLanguage)
        let tileSize = CGSize(width: style["size"][0].number, height: style["size"][1].number)
        let bar = store.barMetrics
        let options = model["options"].array
        let sizes = options.map { toolOptionSize($0, vertical: vertical, width: size.width, tile: tileSize,
            preferences: preferences, textSize: textSize, bar: bar, language: store.interfaceLanguage) }
        let layout = ToolbarUI.cached(["type": "options_layout", "width": size.width, "height": size.height,
            "axis": vertical ? "vertical" : "horizontal", "sizes": sizes.map { [$0.width, $0.height] },
            "button": style["size"].raw, "gap": style["gap"].number], language: store.interfaceLanguage)
        ZStack(alignment: .topLeading) {
            Color.clear.contentShape(Rectangle())
                .modifier(WorkspaceDrag(workspace: store.workspace, item: item, surface: .tile, context: item, canDrag: false))
            ForEach(options.indices, id: \.self) { index in
                let bounds = layout["fields"][index]
                if !bounds.isNull {
                    ToolOptionField(store: store, option: options[index], iconSize: CGFloat(panel["tile_icon_size"].number),
                        vertical: vertical, labeled: style["labeled"].bool, style: panel["tile_style"].string, preferences: preferences,
                        stacked: bounds["width"].number < tileSize.width * CGFloat(options[index]["Choice"]["items"].array.count),
                        bar: vertical ? nil : bar) {
                        store.toolbarEdit(model, $0, completion: $1)
                    }
                        .frame(width: bounds["width"].number, height: bounds["height"].number)
                        .modifier(WorkspaceControlSurface(workspace: store.workspace))
                        .offset(x: bounds["x"].number, y: bounds["y"].number)
                }
            }
            ToolOptionsMore(store: store, panel: panel, tile: tile, item: item)
                .placed(layout["more"])
        }
    }
}

private struct ToolOptionsMore: View {
    @ObservedObject var store: EditorStore
    let panel: JSON
    let tile: JSON
    let item: JSON
    var body: some View {
        let source = store.contentDrawers.sources["tool"]
        button(joined: source?.opens(tile: tile, in: panel) == true ? source?.direction : nil)
    }
    private func button(joined: String?) -> some View {
        Button {
            guard !store.workspace.input.contact.consumeClick() else { return }
            store.dispatch(["type": "activate_tile", "panel": panel["id"].raw, "tile": tile["id"].raw])
        } label: {
            SharedIcon(name: "more", size: CGFloat(panel["tile_icon_size"].number))
                .frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle())
        }.buttonStyle(EditorControlButtonStyle(joinedEdge: joined,
            drawerBackground: joined == nil ? nil : .clear, corner: .half))
            .accessibilityLabel("More tool options").help("More tool options")
            .accessibilityIdentifier("toolbar-more-\(tile["id"].uint)")
            .modifier(WorkspaceDrag(workspace: store.workspace, item: item, surface: .tile, context: item))
    }
}

typealias ToolOptionEdit = (Any, @escaping @MainActor (String?) -> Void) -> Void

private let captionPadding: CGFloat = 10, captionGap: CGFloat = 6, choicePadding: CGFloat = 8, chevronSize: CGFloat = 12, gridCell: CGFloat = 18

struct BarMetrics {
    static let dividerSlot = CGFloat(ToolbarUI.metrics["divider"]["size"].number)
    static let captionLeading: CGFloat = 12, captionTrailing: CGFloat = 8, textPadding: CGFloat = 10
    let tile: CGFloat
    let gap: CGFloat
    let icon: CGFloat
    let control: CGFloat
    var clear: CGFloat { (tile - control) / 2 }
}

extension EditorStore {
    var barMetrics: BarMetrics {
        let small = ToolbarUI.cached(["type": "style", "style": "small"], language: interfaceLanguage)
        return BarMetrics(tile: CGFloat(small["size"][1].number), gap: CGFloat(small["gap"].number),
            icon: CGFloat(small["icon"].number), control: panelMetrics.height)
    }
}

struct ToolbarDivider: View {
    let vertical: Bool
    let color: Color
    var body: some View {
        GeometryReader { geometry in
            if geometry.size.width > 0 && geometry.size.height > 0 {
                Rectangle().fill(color)
                    .frame(width: vertical ? nil : 1, height: vertical ? 1 : nil)
                    .padding(vertical ? .horizontal : .vertical, CGFloat(ToolbarUI.metrics["divider"]["inset"].number))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }
}

@MainActor func toolOptionSize(_ option: JSON, vertical: Bool, width: CGFloat, tile: CGSize, preferences: JSON, textSize: CGFloat,
    bar: BarMetrics, caption: String? = nil, language: String = "en") -> CGSize {
    func text(_ value: String) -> CGFloat { ceil(toolbarTextWidth(value, size: textSize)) }
    func boxed(_ content: CGFloat, height: CGFloat) -> CGSize {
        vertical ? CGSize(width: content, height: height) : CGSize(width: content + 2 * bar.clear, height: tile.height)
    }
    if !option["Checklist"].isNull {
        let list = option["Checklist"], items = list["items"].array
        return CGSize(width: max(text(list["label"].string), items.map { text($0["label"].string) + ToolCommandToggle.intrinsicSize.width + captionGap }.max() ?? 0),
            height: CGFloat(items.count + 1) * bar.control)
    }
    if !option["Range"].isNull { return boxed(preferences["sliders"].bool ? 280 : 100, height: 28) }
    if !option["Gradient"].isNull { return vertical ? CGSize(width: width, height: bar.control) : boxed(120, height: bar.control) }
    let choice = option["Choice"]
    if choice["labeled"].bool {
        let cell = ToolbarUI.cached(["type": "choice_style", "labeled": true], language: language)["size"]
        return boxed(text(choice["label"].string) + 8 + CGFloat(cell[0].number) * CGFloat(choice["items"].array.count),
            height: CGFloat(cell[1].number))
    }
    if choice["columns"].uint > 0 {
        let columns = CGFloat(choice["columns"].uint), rows = (CGFloat(choice["items"].array.count) / columns).rounded(.up)
        return CGSize(width: columns * gridCell + (vertical ? 0 : 2 * bar.clear), height: rows * gridCell)
    }
    if !choice.isNull && choice["segmented"].bool {
        let items = choice["items"].array, count = CGFloat(items.count)
        if caption != nil {
            return boxed(items.map { choicePadding * 2 + bar.icon + captionGap + text($0["label"].string) }.reduce(0, +), height: tile.height)
        }
        return vertical ? CGSize(width: width, height: tile.height * (width < tile.width * count ? count : 1))
            : CGSize(width: tile.width * count, height: tile.height)
    }
    if !option["Action"].isNull && option["Action"]["state"]["icon"].string.isEmpty {
        let action = option["Action"], label = caption ?? action["state"]["label"].string
        let control = action["checkable"].bool ? ToolCommandToggle.intrinsicSize : CGSize(width: captionPadding * 2, height: bar.control)
        return boxed(text(label) + control.width + captionGap, height: control.height)
    }
    if !option["Action"].isNull, let caption {
        return caption.isEmpty ? CGSize(width: tile.height, height: tile.height)
            : boxed(captionPadding * 2 + bar.icon + captionGap + text(caption), height: tile.height)
    }
    if vertical || !option["Action"].isNull { return tile }
    if !choice.isNull && caption != nil {
        let widest = choice["items"].array.map { text($0["label"].string) }.max() ?? 0
        return boxed(captionPadding * 2 + bar.icon + captionGap * 2 + widest + chevronSize, height: tile.height)
    }
    if !choice.isNull {
        let widest = choice["items"].array.map { text($0["label"].string) }.max() ?? 0
        return boxed(choicePadding * 2 + bar.icon + captionGap * 2 + widest + chevronSize, height: bar.control)
    }
    let field = option["Numeric"]
    let samples = ToolbarUI.cached(["type": "numeric_info", "id": field["id"].raw, "control": field["numeric"].raw,
        "compact": true, "units": true], language: language)["samples"].array
    let valueWidth = (samples.map { toolbarTextWidth($0.string.map { $0.isNumber ? "8" : String($0) }.joined(), size: textSize) }.max() ?? 0) + 14
    let labelWidth = preferences["text"].bool ? toolbarTextWidth(field["label"].string, size: textSize) : 16
    return boxed(labelWidth + 4 + valueWidth + (preferences["sliders"].bool ? 62 : 0), height: bar.control)
}

struct ToolOptionField: View {
    @ObservedObject var store: EditorStore
    let option: JSON
    let iconSize: CGFloat
    let vertical: Bool
    let labeled: Bool
    let style: String
    let preferences: JSON
    let stacked: Bool
    var bar: BarMetrics? = nil
    var caption: String?
    var prefix = "toolbar"
    var accent = false
    let edit: ToolOptionEdit
    private var tiled: Bool {
        guard !option["Action"].isNull else { return false }
        return caption.map(\.isEmpty) ?? !option["Action"]["state"]["icon"].string.isEmpty
    }
    var body: some View {
        if let bar, !tiled {
            if option["Checklist"].isNull && option["Range"].isNull && option["Choice"]["columns"].uint == 0 {
                field.frame(height: bar.control).padding(.horizontal, bar.clear)
            } else {
                field.padding(.horizontal, bar.clear)
            }
        } else { field }
    }
    @ViewBuilder private var field: some View {
        if !option["Checklist"].isNull {
            let list = option["Checklist"]
            VStack(alignment: .leading, spacing: captionGap) {
                Text(list["label"].string).fontWeight(.bold)
                ForEach(Array(list["items"].array.enumerated()), id: \.offset) { index, item in
                    ToolCommandToggle(command: item) { edit(item["action"].raw, { _ in }) }
                        .disabled(!item["enabled"].bool)
                        .accessibilityIdentifier("\(prefix)-check-\(list["id"].string)-\(index)")
                }
            }
        } else if !option["Numeric"].isNull {
            ToolbarNumberField(store: store, field: option["Numeric"], vertical: vertical,
                labeled: labeled, style: style, preferences: preferences, edit: edit)
        } else if !option["Choice"].isNull {
            ToolbarChoiceField(store: store, choice: option["Choice"], vertical: vertical, labeled: labeled, stacked: stacked,
                iconSize: iconSize, captions: caption != nil, prefix: prefix, edit: edit)
        } else if !option["Range"].isNull {
            let range = option["Range"], bounds = range["bounds"].array
            RangeControl(store: store, bounds: bounds, label: range["label"].string, prefix: prefix,
                showSlider: preferences["sliders"].bool) { index, value, completion in
                edit(["type": "set_tool_setting", "id": bounds[index]["id"].raw, "value": value], completion)
            }
        } else if !option["Gradient"].isNull {
            GradientOptionButton(store: store, control: option["Gradient"], prefix: prefix, edit: edit)
        } else if !option["Action"].isNull {
            ToolOptionAction(store: store, command: option["Action"]["state"], checkable: option["Action"]["checkable"].bool,
                iconSize: iconSize, caption: caption, prefix: prefix, accent: accent, edit: edit)
        }
    }
}

private struct GradientOptionButton: View {
    @ObservedObject var store: EditorStore
    let control: JSON
    let prefix: String
    let edit: ToolOptionEdit
    @State private var open = false
    var body: some View {
        Button { open.toggle() } label: {
            GradientPreview(store: store, gradient: control["value"]["value"])
                .clipShape(SquircleShape.control).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel(control["label"].string).help(control["label"].string)
            .accessibilityIdentifier(prefix + "-gradient")
            .editorPopover(isPresented: $open) {
                if open {
                    GradientEditor(store: store, control: control, identifier: prefix + "-gradient-editor", send: edit)
                        .padding(10).frame(width: 260)
                }
            }
    }
}

private struct ToolOptionAction: View {
    @ObservedObject var store: EditorStore
    let command: JSON
    let checkable: Bool
    let iconSize: CGFloat
    let caption: String?
    let prefix: String
    let accent: Bool
    let edit: ToolOptionEdit
    private var palette: EditorPalette { EditorPalette(source: store.state["palette"]) }
    var body: some View {
        let enabled = command["enabled"].bool, highlighted = accent && enabled
        let explanation = command.disabledReason
        Group {
            if checkable && command["icon"].string.isEmpty {
                ToolCommandToggle(command: command) { edit(["type": "invoke", "command": command["id"].raw], { _ in }) }
            } else {
                Button { edit(["type": "invoke", "command": command["id"].raw], { _ in }) } label: {
                    HStack(spacing: captionGap) {
                        if !command["icon"].string.isEmpty { SharedIcon(name: command["icon"].string, size: iconSize) }
                        if let caption = caption ?? (command["icon"].string.isEmpty ? command["label"].string : nil), !caption.isEmpty {
                            Text(caption).lineLimit(1).fixedSize()
                        }
                    }.padding(.horizontal, caption?.isEmpty == false ? captionPadding : 0)
                        .foregroundStyle(highlighted ? palette.accentForeground : palette["text"])
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .background(highlighted ? palette.accent : .clear, in: SquircleShape.tile)
                        .contentShape(Rectangle())
                }.buttonStyle(EditorControlButtonStyle(selected: checkable && command["selected"].bool, corner: .half))
            }
        }
            .disabled(!enabled).opacity(enabled ? 1 : 0.36)
            .accessibilityLabel(command["label"].string).accessibilityHint(explanation ?? "")
            .help(explanation ?? command["tooltip"].string)
            .accessibilityIdentifier("\(prefix)-action-" + command["id"].string)
            .modifier(DisabledExplanation(reason: explanation, identifier: "\(prefix)-reason-" + command["id"].string))
    }
}

extension JSON {
    var disabledReason: String? {
        let reason = self["disabled_reason"].string
        return self["enabled"].bool || reason.isEmpty ? nil : reason
    }
}

struct DisabledExplanation: ViewModifier {
    let reason: String?
    let identifier: String
    @State private var explaining = false
    func body(content: Content) -> some View {
        content.overlay {
            if reason != nil {
                Color.clear.contentShape(Rectangle()).onTapGesture { explaining = true }.accessibilityHidden(true)
            }
        }.editorPopover(isPresented: $explaining) {
            Text(reason ?? "").fixedSize(horizontal: false, vertical: true).frame(maxWidth: 280, alignment: .leading)
                .padding(10).accessibilityIdentifier(identifier)
        }
    }
}

/// Connected icon choices shared by Tool Options and the Tool settings panel.
struct SegmentedChoiceBar: View {
    @Environment(\.editorPalette) private var surface
    let choice: JSON
    let prefix: String
    let height: CGFloat?
    let iconSize: CGFloat
    var shape = SquircleShape.control
    var stacked = false
    var captions = false
    var labeledCell: CGSize? = nil
    let palette: EditorPalette
    let send: (JSON) -> Void
    private var choiceStyle: JSON { ToolbarUI.cached(["type": "choice_style", "labeled": choice["labeled"].bool]) }
    private var cellSize: CGSize? {
        guard choice["labeled"].bool else { return nil }
        return labeledCell ?? CGSize(width: choiceStyle["size"][0].number, height: choiceStyle["size"][1].number)
    }
    var body: some View {
        if choice["labeled"].bool {
            HStack(spacing: 0) {
                Text(choice["label"].string).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: prefix == "tool" ? 4 : 8)
                bar
            }
        } else if choice["columns"].uint > 0 { grid } else { bar }
    }
    private var grid: some View {
        let items = choice["items"].array, columns = Int(choice["columns"].uint)
        return Grid(horizontalSpacing: 0, verticalSpacing: 0) {
            ForEach(Array(stride(from: 0, to: items.count, by: columns)), id: \.self) { start in
                GridRow {
                    ForEach(start..<min(start + columns, items.count), id: \.self) { index in
                        let item = items[index], selected = item["selected"].bool
                        Button { send(item) } label: {
                            SharedIcon(name: item["icon"].string, size: 6).opacity(selected ? 1 : 0.45)
                                .frame(width: gridCell, height: gridCell)
                                .background(selected ? surface.active : .clear, in: SquircleShape.control).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                            .accessibilityLabel(item["label"].string).help(item["label"].string)
                            .accessibilityAddTraits(selected ? .isSelected : [])
                            .accessibilityIdentifier("\(prefix)-segment-\(choice["id"].string)-\(index)")
                    }
                }
            }
        }.accessibilityElement(children: .contain)
            .accessibilityLabel(choice["label"].string).accessibilityIdentifier("\(prefix)-segments-" + choice["id"].string)
    }
    private var bar: some View {
        let items = choice["items"].array
        let segments = ForEach(items.indices, id: \.self) { index in
            let item = items[index]
            Button { send(item) } label: {
                HStack(spacing: captionGap) {
                    SharedIcon(name: item["icon"].string, size: prefix == "tool" ? 16 : choice["labeled"].bool ? CGFloat(choiceStyle["icon"].number) : iconSize)
                    if captions && !choice["labeled"].bool { Text(item["label"].string).lineLimit(1).fixedSize() }
                }.padding(.horizontal, captions && !choice["labeled"].bool ? choicePadding : 0)
                    .frame(maxWidth: captions && !choice["labeled"].bool ? nil : .infinity, maxHeight: .infinity)
                    .background(item["selected"].bool ? surface.active : palette.controlFill,
                        in: shape.segment(index, of: items.count, stacked: stacked))
                    .contentShape(Rectangle())
                    .frame(width: cellSize?.width, height: cellSize?.height)
            }.buttonStyle(.plain)
                .accessibilityLabel(item["label"].string).help(item["disabled_reason"].isNull ? item["label"].string : item["disabled_reason"].string)
                .accessibilityAddTraits(item["selected"].bool ? .isSelected : [])
                .accessibilityIdentifier("\(prefix)-segment-\(choice["id"].string)-\(index)")
        }
        return Group {
            if stacked { VStack(spacing: 0) { segments } } else { HStack(spacing: 0) { segments } }
        }.frame(height: height)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(choice["label"].string).accessibilityIdentifier("\(prefix)-segments-" + choice["id"].string)
    }
}

private struct ToolbarChoiceField: View {
    @ObservedObject var store: EditorStore
    let choice: JSON
    let vertical: Bool
    let labeled: Bool
    let stacked: Bool
    let iconSize: CGFloat
    let captions: Bool
    let prefix: String
    let edit: ToolOptionEdit
    @State private var open = false
    private var palette: EditorPalette { EditorPalette(source: store.state["palette"]) }
    private var items: [JSON] { choice["items"].array }
    var body: some View {
        if choice["segmented"].bool {
            let control = store.panelMetrics.height
            SegmentedChoiceBar(choice: choice, prefix: prefix, height: choice["labeled"].bool || vertical || captions ? nil : control,
                iconSize: vertical ? iconSize : store.panelMetrics.icon,
                shape: choice["labeled"].bool ? SquircleShape.control : vertical ? SquircleShape.tile : SquircleShape.control,
                stacked: !choice["labeled"].bool && vertical && stacked, captions: captions,
                labeledCell: prefix == "tool" ? CGSize(width: control, height: control)
                    : vertical ? nil : CGSize(width: CGFloat(ToolbarUI.cached(["type": "choice_style", "labeled": true])["size"][0].number), height: control),
                palette: palette) { item in
                edit(item["action"].raw, { _ in })
            }
        } else {
            let selected = items.first { $0["selected"].bool } ?? items.first ?? JSON()
            Button { open = true } label: {
                HStack(spacing: captionGap) {
                    SharedIcon(name: selected["icon"].string, size: store.panelMetrics.icon)
                    if !vertical || labeled { Text(selected["label"].string).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading) }
                    if !vertical { SharedIcon(name: "chevron-down", size: chevronSize) }
                }.padding(.horizontal, vertical && !labeled ? 2 : captions ? captionPadding : choicePadding)
                    .frame(maxWidth: .infinity, maxHeight: vertical || captions ? .infinity : store.panelMetrics.height)
                    .background(vertical || captions ? Color.clear : palette.controlFill, in: SquircleShape.control)
                    .contentShape(Rectangle())
            }.buttonStyle(.plain)
                .accessibilityLabel(choice["label"].string).accessibilityValue(selected["label"].string)
                .help(choice["label"].string)
                .accessibilityIdentifier("\(prefix)-choice-" + choice["id"].string)
                .editorPopover(isPresented: $open) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(items.indices, id: \.self) { index in
                            let item = items[index]
                            Button {
                                open = false; edit(item["action"].raw, { _ in })
                            } label: {
                                HStack(spacing: 8) {
                                    SharedIcon(name: item["icon"].string)
                                    Text(item["label"].string).frame(maxWidth: .infinity, alignment: .leading)
                                    if item["selected"].bool { SharedIcon(name: "selection-checked", size: 12) }
                                }.padding(.horizontal, 10).frame(minHeight: 32).contentShape(Rectangle())
                            }.buttonStyle(EditorControlButtonStyle(selected: item["selected"].bool))
                                .accessibilityIdentifier("\(prefix)-choice-\(choice["id"].string)-\(index)")
                        }
                    }.padding(6).frame(width: 220)
                }
        }
    }
}

private struct ToolbarNumberField: View {
    @ObservedObject var store: EditorStore
    let field: JSON
    let vertical: Bool
    let labeled: Bool
    let style: String
    let preferences: JSON
    let edit: ToolOptionEdit
    @State private var open = false
    @State private var scrubStart: Double?
    @State private var scrubY: CGFloat?
    private var id: String { field["id"].string }
    private var control: JSON { field["numeric"] }
    private var value: Double { field["value"].number }
    private func change(_ next: Double, _ completion: @escaping @MainActor (String?) -> Void = { _ in }) {
        edit(["type": "set_tool_setting", "id": id, "value": next], completion)
    }
    private func resolve(_ operation: [String: Any]) {
        if let result = try? store.resolveNumber(control, value: value, operation: operation) { change(result["value"].number) }
    }
    var body: some View {
        let icon = ToolbarUI.cached(["type": "numeric_info", "id": field["id"].raw, "control": control.raw,
            "compact": true, "units": true], language: store.interfaceLanguage)["icon"].string
        if vertical {
            let shown = ToolbarUI.formatted(control, value: value, units: style != "small", language: store.interfaceLanguage)
            let bare = ToolbarUI.formatted(control, value: value, units: false, language: store.interfaceLanguage)
            Button { open = true } label: {
                Group {
                    if labeled {
                        HStack(spacing: 6) {
                            SharedIcon(name: icon)
                            VStack(alignment: .leading, spacing: 0) {
                                Text(field["label"].string).lineLimit(1)
                                ToolbarFaceValue(text: shown["text"].string, bare: bare["text"].string, small: false)
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }.padding(.horizontal, 8)
                    } else {
                        VStack(spacing: 0) {
                            SharedIcon(name: icon)
                            ToolbarFaceValue(text: shown["text"].string, bare: bare["text"].string, small: style == "small")
                        }.padding(.horizontal, 2)
                    }
                }.padding(.vertical, style == "small" ? 1 : 3)
                    .frame(maxWidth: .infinity, maxHeight: .infinity).contentShape(Rectangle())
            }.buttonStyle(EditorControlButtonStyle())
                .overlay {
                    ControlInput(identity: id, contact: { event in
                        switch event.phase {
                        case "down": scrubY = event.surfacePoint.y
                        case "move", "up":
                            guard let y = scrubY else { return }
                            let delta = Double(y - event.surfacePoint.y)
                            if event.source != "mouse", abs(delta) >= 8 || scrubStart != nil {
                                if scrubStart == nil {
                                    scrubStart = shown["fill"].number
                                    if field["preview"].bool { edit(["type": "tool_setting_contact", "id": id, "phase": "down"], { _ in }) }
                                }
                                resolve(["type": "position", "position": (scrubStart ?? shown["fill"].number) + delta / 200])
                            }
                            if event.phase == "up" {
                                scrubY = nil
                                if scrubStart == nil { if event.inside { open = true } } else { finishScrub("up") }
                            }
                        case "cancel": scrubY = nil; finishScrub("cancel")
                        default: break
                        }
                    }, wheel: { steps in resolve(["type": "step", "steps": steps]) }).accessibilityHidden(true)
                }
                .onDisappear { finishScrub("cancel") }
                .accessibilityLabel(field["label"].string).accessibilityValue(shown["text"].string)
                .accessibilityIdentifier("toolbar-setting-" + id)
                .editorPopover(isPresented: $open, placement: .inward) {
                    NumberControl(store: store, label: field["label"].string, value: value, control: control,
                        identifier: "toolbar-popover-" + id, gestureChange: field["preview"].bool ? { phase, value, completion in
                            edit(["type": "tool_setting_contact", "id": id, "phase": phase, "value": value], completion)
                        } : nil, reset: { edit(["type": "reset_tool_setting", "id": id], { _ in }) }) { next, completion in change(next, completion) }
                        .padding(10).frame(width: 240)
                }
        } else {
            HStack(spacing: 4) {
                Group {
                    if preferences["text"].bool {
                        Text(field["label"].string).lineLimit(1)
                            .frame(width: toolbarTextWidth(field["label"].string, size: store.catalog["text_size_pt"].number * 4 / 3), alignment: .leading)
                    }
                    else { SharedIcon(name: icon) }
                }.accessibilityLabel(field["label"].string)
                    .onTapGesture(count: 2) { edit(["type": "reset_tool_setting", "id": id], { _ in }) }
                NumberControl(store: store, label: field["label"].string, value: value, control: control,
                    identifier: "toolbar-" + id, inline: true,
                    toolbar: NumberControl.Toolbar(slider: preferences["sliders"].bool),
                    gestureChange: field["preview"].bool ? { phase, value, completion in
                        edit(["type": "tool_setting_contact", "id": id, "phase": phase, "value": value], completion)
                    } : nil) { next, completion in
                    change(next, completion)
                }
            }.accessibilityElement(children: .contain).accessibilityIdentifier("toolbar-setting-" + id)
        }
    }
    private func finishScrub(_ phase: String) {
        guard scrubStart != nil else { return }
        scrubStart = nil
        if field["preview"].bool { edit(["type": "tool_setting_contact", "id": id, "phase": phase], { _ in }) }
    }
}

private struct ToolbarFaceValue: View {
    let text: String
    let bare: String
    let small: Bool
    var body: some View {
        ViewThatFits(in: .horizontal) {
            Text(text).lineLimit(1).fixedSize()
            Text(bare).lineLimit(1).font(small && bare.count >= 4 ? .system(size: 11 * 4 / 3 * 0.9) : nil).fixedSize()
        }.monospacedDigit()
    }
}

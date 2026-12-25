import XCTest
import UIKit

private struct SmokeFailure: Error {
    let message: String
}

private struct Frame {
    let image: UIImage
    let width: Int
    let height: Int
    let nativeSize: CGSize
    private let bytes: [UInt8]

    init(_ shot: XCUIScreenshot, size: CGSize, orientation: UIDeviceOrientation) throws {
        let source = shot.image
        guard let raw = source.cgImage else { throw SmokeFailure(message: "Missing screenshot pixels") }
        var rotation = source.imageOrientation
        if rotation == .up && raw.width < raw.height && size.width > size.height {
            rotation = orientation == .landscapeLeft ? .left : .right
        }
        if rotation == .up {
            image = source
        } else {
            let oriented = UIImage(cgImage:raw,scale:1,orientation:rotation)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            format.opaque = true
            image = UIGraphicsImageRenderer(size:oriented.size,format:format).image { _ in
                oriented.draw(in:CGRect(origin:.zero,size:oriented.size))
            }
        }
        guard let cg = image.cgImage else { throw SmokeFailure(message:"Missing oriented screenshot") }
        nativeSize = CGSize(width:cg.width,height:cg.height)
        let width = Int(size.width.rounded())
        let height = Int(size.height.rounded())
        self.width = width
        self.height = height
        guard width > 0, height > 0 else { throw SmokeFailure(message: "Empty app frame") }
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let ok = rgba.withUnsafeMutableBytes { data -> Bool in
            guard let context = CGContext(data: data.baseAddress, width: width, height: height,
                    bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard ok else { throw SmokeFailure(message: "Cannot decode screenshot") }
        bytes = rgba
    }

    func luminance(_ x: Int, _ y: Int) -> Int {
        let i = (y * width + x) * 4
        return (Int(bytes[i])*3 + Int(bytes[i+1])*6 + Int(bytes[i+2])) / 10
    }

    func region(_ rect: CGRect) -> [(Int, Int)] {
        let x = Int(rect.minX * CGFloat(width))..<Int(rect.maxX * CGFloat(width))
        let y = Int(rect.minY * CGFloat(height))..<Int(rect.maxY * CGFloat(height))
        return y.flatMap { row in x.map { ($0,row) } }
    }

    func spread(_ rect: CGRect) -> Int {
        let values = region(rect).map { luminance($0.0,$0.1) }
        return (values.max() ?? 0) - (values.min() ?? 0)
    }

    func darkened(from before: Frame, in rect: CGRect) -> Int {
        guard width == before.width, height == before.height else { return 0 }
        return region(rect).filter { x,y in
            let delta = before.luminance(x,y) - luminance(x,y)
            return delta > 35
        }.count
    }

    func inkWidth(in rect: CGRect) -> Int {
        let xs = region(rect).filter { luminance($0.0,$0.1) < 100 }.map { $0.0 }
        guard let left = xs.min(), let right = xs.max() else { return 0 }
        return right-left+1
    }

    func headerInk() -> (left: CGRect, right: CGRect)? {
        let rows = min(56, height)
        let samples = stride(from: 0, to: width, by: 4).flatMap { x in
            stride(from: 0, to: rows, by: 4).map { luminance(x,$0) }
        }.sorted()
        let background = samples[samples.count/2]
        guard background > 120 else { return nil }
        func ink(_ range: Range<Int>) -> CGRect? {
            var x0 = width, x1 = -1, y0 = height, y1 = -1
            for y in 0..<rows {
                for x in range where luminance(x,y) < min(background-45,100) {
                    x0 = min(x0,x); x1 = max(x1,x); y0 = min(y0,y); y1 = max(y1,y)
                }
            }
            guard x1 - x0 >= 8, y1 - y0 >= 8 else { return nil }
            return CGRect(x:x0,y:y0,width:x1-x0+1,height:y1-y0+1)
        }
        guard let left = ink(0..<width/4), let right = ink((width*3/4)..<width) else { return nil }
        guard left.minX >= 2, right.maxX <= CGFloat(width-2),
              left.minX < CGFloat(width)*0.15, right.maxX > CGFloat(width)*0.85,
              min(left.minY,right.minY) >= 1 else { return nil }
        return (left,right)
    }

    func rendered(phone: Bool) -> Bool {
        abs(nativeSize.width / nativeSize.height - CGFloat(width)/CGFloat(height)) < 0.01
            && (phone || headerInk() != nil) && spread(CGRect(x:0.08,y:0.10,width:0.84,height:0.84)) > 15
            && luminance(width/2,height/2) > 160
    }
}

@MainActor private func openDrawing(_ app: XCUIApplication) {
    let elements = app.descendants(matching:.any)
    let canvas = elements.matching(NSPredicate(format:"label == %@", "Drawing canvas")).firstMatch
    if canvas.waitForExistence(timeout:5) { return }
    let new = elements.matching(NSPredicate(format:"label == %@ OR label == %@ OR label == %@", "New drawing", "New", "New…")).firstMatch
    XCTAssertTrue(new.waitForExistence(timeout:60), app.debugDescription)
    new.tap()
    for label in ["Presets", "Sketch", "Sketchbook A4", "Select", "Create"] {
        let control = elements.matching(NSPredicate(format:"label == %@", label)).firstMatch
        XCTAssertTrue(control.waitForExistence(timeout:10), label + "\n" + app.debugDescription)
        control.tap()
    }
    XCTAssertTrue(canvas.waitForExistence(timeout:30), app.debugDescription)
}

@MainActor private func brushColor(_ app: XCUIApplication) -> XCUIElement {
    app.descendants(matching:.any).matching(NSPredicate(
        format:"(identifier BEGINSWITH %@ OR identifier BEGINSWITH %@) AND label == %@",
        "header-item-", "phone-tool-", "Brush color")).firstMatch
}

final class SmokeTests: XCTestCase {
    @MainActor func testPaletteKeyboardLifecycle() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier:"art.capycanvas.ctkbringup")
        XCUIDevice.shared.orientation = .landscapeLeft
        if app.state != .runningForeground { app.activate() }
        openDrawing(app)
        let elements = app.descendants(matching:.any)
        let color = brushColor(app)
        let phone = UIDevice.current.userInterfaceIdiom == .phone
        let chooser = elements.matching(identifier:"palette-chooser").firstMatch
        let paletteTab = elements.matching(identifier:"panel-tab-palettes").firstMatch
        let search = elements.matching(NSPredicate(format:"label == %@", "Find a palette")).firstMatch
        let keyboard = app.keyboards.firstMatch
        XCTAssertTrue(color.waitForExistence(timeout:30), app.debugDescription)

        func tap(_ element: XCUIElement) {
            XCTAssertTrue(element.waitForExistence(timeout:10))
            element.coordinate(withNormalizedOffset:CGVector(dx:0.5,dy:0.5)).tap()
        }
        func noKeyboard(_ step: String) {
            XCTAssertFalse(keyboard.waitForExistence(timeout:2), step)
        }
        func capture(_ name: String) {
            let attachment = XCTAttachment(screenshot:XCUIScreen.main.screenshot())
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
        for cycle in 1...3 {
            tap(color)
            if !chooser.waitForExistence(timeout:3) { tap(paletteTab) }
            XCTAssertTrue(chooser.waitForExistence(timeout:10))
            noKeyboard("opening Palettes must not focus a field")
            tap(chooser)
            XCTAssertTrue(search.waitForExistence(timeout:10))
            noKeyboard("opening the palette browser must not focus search")
            capture("palette-\(cycle)-browse")
            tap(search)
            XCTAssertTrue(keyboard.waitForExistence(timeout:10), "explicit field contact must show the keyboard")
            capture("palette-\(cycle)-keyboard")
            let appFrame = app.frame
            var dismissX: CGFloat = 0.25
            if phone {
                let drawer = elements.matching(identifier:"tool-drawer").firstMatch
                let capy = elements.matching(identifier:"phone-capy").firstMatch
                XCTAssertTrue(drawer.exists && capy.exists)
                XCTAssertGreaterThan(drawer.frame.minX,capy.frame.maxX)
                dismissX = ((drawer.frame.minX + capy.frame.maxX) / 2 - appFrame.minX) / appFrame.width
            }
            app.coordinate(withNormalizedOffset:CGVector(dx:dismissX,dy:0.32)).tap()
            XCTAssertTrue(keyboard.waitForNonExistence(timeout:10), "canvas contact must dismiss the keyboard")
            XCTAssertTrue(chooser.waitForNonExistence(timeout:10), "canvas contact must dismiss the drawer")
            XCTAssertEqual(app.state,.runningForeground)
            let frame = try Frame(XCUIScreen.main.screenshot(),size:app.frame.size,orientation:XCUIDevice.shared.orientation)
            XCTAssertTrue(color.exists, "the editor chrome must remain available")
            XCTAssertTrue(frame.rendered(phone:phone), "canvas must remain rendered after the responder transition")
            capture("palette-\(cycle)-canvas")
        }
    }

    @MainActor func testCanvas() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier:"art.capycanvas.ctkbringup")
        let fixture = XCUIApplication(bundleIdentifier:"art.capycanvas.ctkbringup.smoke-fixture")
        let replayURL = try XCTUnwrap(Bundle(for:Self.self).url(forResource:"replay",withExtension:"json"))
        let replay = try JSONDecoder().decode([String:[[[Double]]]].self,from:Data(contentsOf:replayURL))
        XCTAssertNotEqual(app.state,.notRunning)
        XCUIDevice.shared.orientation = .portrait
        if app.state != .runningForeground { app.activate() }
        openDrawing(app)
        let phone = UIDevice.current.userInterfaceIdiom == .phone

        func attach(_ image: UIImage, _ name: String) {
            let a = XCTAttachment(image:image)
            a.name = name; a.lifetime = .keepAlways; add(a)
        }
        func frame() throws -> Frame {
            try Frame(XCUIScreen.main.screenshot(),size:app.frame.size,orientation:XCUIDevice.shared.orientation)
        }
        func awaitFrame(_ name: String, _ condition: (Frame)->Bool) throws -> Frame {
            let deadline = Date().addingTimeInterval(30)
            repeat {
                let f = try frame()
                if condition(f) { attach(f.image,name); return f }
                if Date() >= deadline {
                    attach(f.image,"failed-"+name)
                    XCTFail("Expected rendered frame: "+name)
                    throw SmokeFailure(message:name)
                }
                Thread.sleep(forTimeInterval:0.25)
            } while true
        }
        func touches(_ name: String, offsetY: Double = 0) throws {
            XCTAssertEqual(app.state,.runningForeground)
            var contacts = try XCTUnwrap(replay[name])
            XCTAssertTrue((1...2).contains(contacts.count))
            for i in contacts.indices {
                XCTAssertGreaterThanOrEqual(contacts[i].count,2)
                var previous = -1.0
                for j in contacts[i].indices {
                    let p = contacts[i][j]
                    XCTAssertEqual(p.count,3)
                    XCTAssertTrue(p[0].isFinite && p[0]>previous)
                    XCTAssertTrue((0...1).contains(p[1]) && (0...1).contains(p[2]+offsetY))
                    contacts[i][j][2] += offsetY
                    previous = p[0]
                }
            }
            let done = expectation(description:name)
            var eventError: Error?
            ReplayTouches(app,contacts.map { $0.map { $0.map { NSNumber(value:$0) } } },app.frame) { error in
                eventError = error
                done.fulfill()
            }
            wait(for:[done],timeout:15)
            if let error = eventError { throw error }
        }
        func header(_ f: Frame, _ name: String, safe: [CGFloat]) throws {
            let ink = try XCTUnwrap(f.headerInk())
            print("SMOKE_HEADER \(name) size=\(f.width)x\(f.height) native=\(f.nativeSize) safe=\(safe) left=\(ink.left) right=\(ink.right)")
            XCTAssertLessThan(ink.left.minX,CGFloat(f.width)*0.15)
            XCTAssertGreaterThan(ink.right.maxX,CGFloat(f.width)*0.85)
            XCTAssertGreaterThanOrEqual(ink.left.minX,safe[1]+2)
            XCTAssertLessThanOrEqual(ink.right.maxX,CGFloat(f.width)-safe[2]-2)
            XCTAssertGreaterThanOrEqual(min(ink.left.minY,ink.right.minY),safe[0])
            let image = try XCTUnwrap(f.image.cgImage)
            let crop = try XCTUnwrap(image.cropping(to:CGRect(x:0,y:0,width:image.width,
                height:Int(CGFloat(image.height)*56/CGFloat(f.height)))))
            attach(UIImage(cgImage:crop),name+"-header")
        }
        func phoneControls() -> (menu: CGRect, color: CGRect) {
            let menu = app.descendants(matching:.any).matching(identifier:"phone-capy").firstMatch
            let color = brushColor(app)
            XCTAssertTrue(menu.exists)
            XCTAssertTrue(color.exists)
            return (menu.frame, color.frame)
        }
        func phoneHeader(_ f: Frame, controls: (menu: CGRect, color: CGRect)) {
            let bounds = CGRect(x:0,y:0,width:f.width,height:f.height)
            XCTAssertTrue(bounds.contains(controls.menu), "phone menu outside viewport")
            XCTAssertTrue(bounds.contains(controls.color), "phone color outside viewport")
            if f.width < f.height {
                XCTAssertGreaterThan(controls.color.midX,controls.menu.midX)
            } else {
                XCTAssertGreaterThan(controls.color.midY,controls.menu.midY)
            }
        }
        func safeArea(_ orientation: UIDeviceOrientation, matching frame: Frame) throws -> [CGFloat] {
            XCUIDevice.shared.orientation = orientation
            let predicate = NSPredicate { _,_ in
                fixture.frame.size == CGSize(width:frame.width,height:frame.height)
            }
            wait(for:[XCTNSPredicateExpectation(predicate:predicate,object:nil)],timeout:10)
            let label = fixture.staticTexts["safe-area"]
            XCTAssertTrue(label.waitForExistence(timeout:10))
            let values = label.label.split(separator:" ").compactMap { Double($0).map { CGFloat($0) } }
            XCTAssertEqual(values.count,4)
            return values
        }

        let start = try awaitFrame("portrait-first") { $0.height > $0.width && $0.rendered(phone:phone) }
        let portraitControls = phone ? phoneControls() : nil
        let band = CGRect(x:0.30,y:0.44,width:0.40,height:0.08)
        try touches("drag")
        let ink = try awaitFrame("ink") { $0.darkened(from:start,in:band)>50 }
        print("SMOKE_INK darkened=\(ink.darkened(from:start,in:band))")
        try touches("pinch")
        let view = CGRect(x:0.17,y:0.20,width:0.66,height:0.60)
        let inkWidth = ink.inkWidth(in:view)
        XCTAssertGreaterThan(inkWidth,50)
        let zoom = try awaitFrame("pinch") { $0.rendered(phone:phone) && $0.inkWidth(in:view) > inkWidth*6/5 }
        print("SMOKE_PINCH ink width \(inkWidth) -> \(zoom.inkWidth(in:view)) pt")

        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for:.runningBackground,timeout:10) || app.state == .runningBackgroundSuspended)
        app.activate()
        let resumed = try awaitFrame("foreground") { $0.rendered(phone:phone) && $0.width == start.width }
        try touches("drag",offsetY:0.15)
        let secondBand = band.offsetBy(dx:0,dy:0.15)
        let second = try awaitFrame("foreground-ink") { $0.darkened(from:resumed,in:secondBand)>50 }
        print("SMOKE_RESUMED darkened=\(second.darkened(from:resumed,in:secondBand))")

        XCUIDevice.shared.orientation = .landscapeLeft
        let landscape = try awaitFrame("landscape") { $0.width == start.height && $0.height == start.width && $0.nativeSize.width == start.nativeSize.height && $0.nativeSize.height == start.nativeSize.width && $0.rendered(phone:phone) }
        let landscapeControls = phone ? phoneControls() : nil
        if let portraitControls, let landscapeControls {
            phoneHeader(start,controls:portraitControls)
            phoneHeader(landscape,controls:landscapeControls)
        } else {
            fixture.launch()
            let portraitSafe = try safeArea(.portrait,matching:start)
            let landscapeSafe = try safeArea(.landscapeLeft,matching:landscape)
            try header(start,"portrait",safe:portraitSafe)
            try header(landscape,"landscape",safe:landscapeSafe)
        }
        print("SMOKE PASS")
    }
}

import SwiftUI

@main struct SafeAreaFixture: App {
    var body: some Scene {
        WindowGroup {
            GeometryReader { geometry in
                let insets = geometry.safeAreaInsets
                Text("\(insets.top) \(insets.leading) \(insets.trailing) \(insets.bottom)")
                    .accessibilityIdentifier("safe-area")
            }
            .statusBarHidden(true)
        }
    }
}

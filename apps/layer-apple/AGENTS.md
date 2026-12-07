# Apple clients

Start with the [Apple guide](../../docs/development/apple.md). This SwiftUI app is
the released Apple client until the release switches to `apps/layer-apple-gpu`;
new UI work goes to the [GPU UI toolkit](../../docs/ui/toolkit.md).

- `CapyCanvas.xcodeproj` is generated: edit `scripts/project.py`, rerun it and
  commit the result.
- Build and test on an Apple Silicon Mac; only the Rust bridge tests run
  elsewhere. Every change must build for both macOS and iPadOS.

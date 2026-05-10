import SwiftUI
import UIKit

/// SwiftUI wrapper around the UIView that hosts the Rust viewport.
/// Stashes the underlying view into the shared ViewportController so the
/// menu bar can dispatch commands against the same handle.
struct IcedViewportRepresentable: UIViewRepresentable {
    let controller: ViewportController

    func makeUIView(context: Context) -> IcedViewportView {
        dlog("makeUIView")
        let v = IcedViewportView(frame: .zero)
        controller.view = v
        return v
    }

    func updateUIView(_ uiView: IcedViewportView, context: Context) {
        dlog("updateUIView: bounds=\(uiView.bounds.size) handle=\(uiView.viewportHandle != nil ? "live" : "nil")")
        controller.view = uiView
    }
}

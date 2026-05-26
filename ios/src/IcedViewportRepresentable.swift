import SwiftUI
import UIKit

/// wraps the Rust viewport UIView and shares it with ViewportController.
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

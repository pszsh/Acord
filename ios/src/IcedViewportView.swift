import UIKit
import QuartzCore

/// CAMetalLayer-backed UIView that owns the Rust viewport handle and pumps
/// CADisplayLink ticks into `viewport_render`. UIKeyInput conformance is what
/// makes the soft keyboard appear when the view becomes first responder.
class IcedViewportView: UIView, UIKeyInput {
    override class var layerClass: AnyClass { CAMetalLayer.self }

    private(set) var viewportHandle: OpaquePointer?
    private var displayLink: CADisplayLink?
    private var isTornDown = false
    private var cachedText: String = ""

    override init(frame: CGRect) {
        super.init(frame: frame)
        commonInit()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        commonInit()
    }

    private func commonInit() {
        backgroundColor = .black
        isMultipleTouchEnabled = false
        if let metalLayer = layer as? CAMetalLayer {
            metalLayer.contentsScale = UIScreen.main.scale
            metalLayer.framebufferOnly = true
            metalLayer.pixelFormat = .bgra8Unorm
            metalLayer.isOpaque = true
            dlog("commonInit: scale=\(UIScreen.main.scale) pixelFormat=bgra8Unorm")
        } else {
            dlog("commonInit: layer is NOT CAMetalLayer — got \(type(of: layer))")
        }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        dlog("didMoveToWindow: window=\(window != nil ? "set" : "nil") handle=\(viewportHandle != nil ? "live" : "nil") tornDown=\(isTornDown) bounds=\(bounds.size)")
        if window != nil && viewportHandle == nil && !isTornDown {
            createViewport()
            startDisplayLink()
            // intentionally NOT becoming first responder here — claiming it on
            // appear conflicts with SwiftUI Menu popovers (see the
            // _UIReparentingView warning when clicking the menu strip).
            // touchesBegan claims it instead, which is the natural moment.
        } else if window == nil {
            teardown()
        }
    }

    override var canBecomeFirstResponder: Bool { true }

    // MARK: - UIKeyInput (soft keyboard)

    var hasText: Bool { true }

    func insertText(_ text: String) {
        guard let h = viewportHandle else {
            dlog("insertText: no handle — dropped \(text.debugDescription)")
            return
        }
        dlog("insertText: \(text.debugDescription) (\(text.utf8.count) bytes)")
        text.withCString { cstr in
            viewport_key_event(h, 0, 0, true, cstr)
            viewport_key_event(h, 0, 0, false, cstr)
        }
    }

    func deleteBackward() {
        guard let h = viewportHandle else {
            dlog("deleteBackward: no handle")
            return
        }
        dlog("deleteBackward")
        "\u{7F}".withCString { cstr in
            viewport_key_event(h, 51, 0, true, cstr)
            viewport_key_event(h, 51, 0, false, cstr)
        }
    }

    private func createViewport() {
        let scale = Float(window?.screen.scale ?? UIScreen.main.scale)
        let w = Float(bounds.width)
        let h = Float(bounds.height)
        if let metalLayer = layer as? CAMetalLayer, metalLayer.device == nil {
            metalLayer.device = MTLCreateSystemDefaultDevice()
            dlog("createViewport: assigned MTLDevice=\(String(describing: metalLayer.device?.name))")
        }
        let viewPtr = Unmanaged.passUnretained(self).toOpaque()
        viewportHandle = viewport_create(viewPtr, w, h, scale)
        dlog("createViewport: bounds=\(w)x\(h) scale=\(scale) handle=\(String(describing: viewportHandle))")
        if w == 0 || h == 0 {
            dlog("createViewport: WARNING bounds are zero — layoutSubviews must fire before paint is meaningful")
        }
    }

    private func destroyViewport() {
        guard let handle = viewportHandle else { return }
        dlog("destroyViewport")
        viewportHandle = nil
        viewport_destroy(handle)
    }

    func teardown() {
        if isTornDown { return }
        dlog("teardown")
        isTornDown = true
        stopDisplayLink()
        if let h = viewportHandle, let cstr = viewport_get_text(h) {
            cachedText = String(cString: cstr)
            viewport_free_string(cstr)
            dlog("teardown: cached \(cachedText.count) chars")
        }
        destroyViewport()
    }

    deinit { teardown() }

    // MARK: - Display link

    private func startDisplayLink() {
        guard displayLink == nil else { return }
        let link = CADisplayLink(target: self, selector: #selector(renderFrame))
        link.add(to: .main, forMode: .common)
        displayLink = link
        dlog("startDisplayLink")
    }

    private func stopDisplayLink() {
        displayLink?.invalidate()
        displayLink = nil
    }

    private var renderCount: Int = 0
    @objc private func renderFrame() {
        if isTornDown { return }
        guard let handle = viewportHandle else { return }
        viewport_render(handle)
        renderCount += 1
        // first frame, then 60th (~1s), then every 600 (~10s) to confirm the loop is alive.
        if renderCount == 1 || renderCount == 60 || renderCount % 600 == 0 {
            let ml = layer as? CAMetalLayer
            dlog("renderFrame #\(renderCount) bounds=\(bounds.width)x\(bounds.height) drawable=\(ml?.drawableSize ?? .zero) scale=\(ml?.contentsScale ?? 0)")
        }
    }

    // MARK: - Resize

    override func layoutSubviews() {
        super.layoutSubviews()
        let scale = Float(window?.screen.scale ?? UIScreen.main.scale)
        if let metalLayer = layer as? CAMetalLayer {
            metalLayer.contentsScale = CGFloat(scale)
            metalLayer.drawableSize = CGSize(
                width: bounds.width * CGFloat(scale),
                height: bounds.height * CGFloat(scale)
            )
            dlog("layoutSubviews: bounds=\(bounds.size) scale=\(scale) drawable=\(metalLayer.drawableSize)")
        }
        guard let handle = viewportHandle else {
            dlog("layoutSubviews: no handle yet")
            return
        }
        viewport_resize(handle, Float(bounds.width), Float(bounds.height), scale)
    }

    // MARK: - Touches

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let h = viewportHandle, let touch = touches.first else { return }
        let p = touch.location(in: self)
        dlog("touchesBegan: \(p)")
        viewport_mouse_event(h, Float(p.x), Float(p.y), 0, true)
        becomeFirstResponder()
        dlog("touchesBegan: firstResponder=\(isFirstResponder)")
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let h = viewportHandle, let touch = touches.first else { return }
        let p = touch.location(in: self)
        viewport_mouse_event(h, Float(p.x), Float(p.y), 255, false)
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let h = viewportHandle, let touch = touches.first else { return }
        let p = touch.location(in: self)
        dlog("touchesEnded: \(p)")
        viewport_mouse_event(h, Float(p.x), Float(p.y), 0, false)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard let h = viewportHandle, let touch = touches.first else { return }
        let p = touch.location(in: self)
        dlog("touchesCancelled: \(p)")
        viewport_mouse_event(h, Float(p.x), Float(p.y), 0, false)
    }

    // MARK: - Hardware keyboard (Magic Keyboard / Smart Keyboard)

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard let h = viewportHandle else {
            super.pressesBegan(presses, with: event)
            return
        }
        for press in presses {
            forwardKey(press, pressed: true, handle: h)
        }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        guard let h = viewportHandle else {
            super.pressesEnded(presses, with: event)
            return
        }
        for press in presses {
            forwardKey(press, pressed: false, handle: h)
        }
    }

    private func forwardKey(_ press: UIPress, pressed: Bool, handle: OpaquePointer) {
        guard let key = press.key else { return }
        let chars = pressed ? key.characters : ""
        dlog("forwardKey: keyCode=\(key.keyCode.rawValue) mods=\(key.modifierFlags.rawValue) pressed=\(pressed) chars=\(chars.debugDescription)")
        chars.withCString { cstr in
            viewport_key_event(handle, UInt32(key.keyCode.rawValue), UInt32(key.modifierFlags.rawValue), pressed, cstr)
        }
    }
}

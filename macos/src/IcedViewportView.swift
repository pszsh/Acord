import AppKit
import SwiftUI

class IcedViewportView: NSView {
    private(set) var viewportHandle: OpaquePointer?
    private var displayLink: CVDisplayLink?
    private var isTornDown = false
    // latest text snapshot from Rust, read each render tick
    private var cachedText: String = ""

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        wantsLayer = true
    }

    override var isFlipped: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    // MARK: - Lifecycle

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil && viewportHandle == nil && !isTornDown {
            createViewport()
            startDisplayLink()
            window?.makeFirstResponder(self)
        } else if window == nil {
            teardown()
        }
    }

    private func createViewport() {
        let scale = Float(window?.backingScaleFactor ?? 2.0)
        let w = Float(bounds.width)
        let h = Float(bounds.height)
        let nsviewPtr = Unmanaged.passUnretained(self).toOpaque()
        viewportHandle = viewport_create(nsviewPtr, w, h, scale)
    }

    private func destroyViewport() {
        guard let handle = viewportHandle else { return }
        viewportHandle = nil
        viewport_destroy(handle)
    }

    /// stops display link, snapshots text, drops the Rust handle. idempotent.
    func teardown() {
        if isTornDown { return }
        isTornDown = true
        stopDisplayLink()
        if let h = viewportHandle, let cstr = viewport_get_text(h) {
            cachedText = String(cString: cstr)
            viewport_free_string(cstr)
        }
        destroyViewport()
    }

    deinit {
        teardown()
    }

    // MARK: - Display Link

    private func startDisplayLink() {
        guard displayLink == nil else { return }
        var link: CVDisplayLink?
        CVDisplayLinkCreateWithActiveCGDisplays(&link)
        guard let link = link else { return }

        let selfPtr = UnsafeMutableRawPointer(Unmanaged.passUnretained(self).toOpaque())
        CVDisplayLinkSetOutputCallback(link, { _, _, _, _, _, userInfo -> CVReturn in
            guard let userInfo = userInfo else { return kCVReturnSuccess }
            let view = Unmanaged<IcedViewportView>.fromOpaque(userInfo).takeUnretainedValue()
            DispatchQueue.main.async {
                view.renderFrame()
            }
            return kCVReturnSuccess
        }, selfPtr)

        CVDisplayLinkStart(link)
        displayLink = link
    }

    private func stopDisplayLink() {
        guard let link = displayLink else { return }
        CVDisplayLinkStop(link)
        displayLink = nil
    }

    private func renderFrame() {
        if isTornDown { return }
        guard let handle = viewportHandle else { return }
        viewport_render(handle)
    }

    // MARK: - Resize

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        resizeViewport()
    }

    override func setBoundsSize(_ newSize: NSSize) {
        super.setBoundsSize(newSize)
        resizeViewport()
    }

    private func resizeViewport() {
        guard let handle = viewportHandle else { return }
        let scale = Float(window?.backingScaleFactor ?? 2.0)
        viewport_resize(handle, Float(bounds.width), Float(bounds.height), scale)
    }

    // MARK: - Mouse Events

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 0, true)
    }

    override func mouseUp(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 0, false)
    }

    override func mouseMoved(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 255, false)
    }

    override func mouseDragged(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        // 255 sentinel = pointer move only, no button state change
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 255, false)
    }

    override func rightMouseDown(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 1, true)
    }

    override func rightMouseUp(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_mouse_event(h, Float(pt.x), Float(pt.y), 1, false)
    }

    override func scrollWheel(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        viewport_scroll_event(h, Float(pt.x), Float(pt.y), Float(event.scrollingDeltaX), Float(event.scrollingDeltaY))
    }

    // MARK: - Key Events

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard viewportHandle != nil else { return super.performKeyEquivalent(with: event) }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let cmd = flags.contains(.command)
        let shift = flags.contains(.shift)
        let chars = event.charactersIgnoringModifiers ?? ""

        if cmd && !shift {
            switch chars {
            case "a", "b", "c", "e", "f", "g", "i", "r", "v", "x", "z", "p", "t",
                 "=", "+", "-", "0":
                keyDown(with: event)
                return true
            default: break
            }
        }
        if cmd && shift {
            switch chars {
            case "g", "z":
                keyDown(with: event)
                return true
            default: break
            }
        }
        return super.performKeyEquivalent(with: event)
    }

    override func keyDown(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let text = event.characters ?? ""
        text.withCString { cstr in
            viewport_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), true, cstr)
        }
    }

    override func keyUp(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        let text = event.characters ?? ""
        text.withCString { cstr in
            viewport_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), false, cstr)
        }
    }

    override func flagsChanged(with event: NSEvent) {
        guard let h = viewportHandle else { return }
        viewport_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), true, nil)
    }

    // MARK: - Text Bridge

    func setText(_ text: String) {
        if isTornDown { return }
        guard let h = viewportHandle else { return }
        cachedText = text
        text.withCString { cstr in
            viewport_set_text(h, cstr)
        }
    }

    func getText() -> String {
        if isTornDown { return cachedText }
        guard let h = viewportHandle else { return cachedText }
        guard let cstr = viewport_get_text(h) else { return cachedText }
        let result = String(cString: cstr)
        viewport_free_string(cstr)
        cachedText = result
        return result
    }

    /// drains the document's archive zip bytes.
    func takeSidecarBytes() -> Data? {
        if isTornDown { return nil }
        guard let h = viewportHandle else { return nil }
        var len: UInt = 0
        guard let ptr = viewport_take_sidecar_bytes(h, &len), len > 0 else { return nil }
        let data = Data(bytes: ptr, count: Int(len))
        viewport_free_bytes(ptr, len)
        return data
    }

    /// applies an archive zip's metadata back into the document.
    func applySidecarBytes(_ data: Data) {
        if isTornDown { return }
        guard let h = viewportHandle, !data.isEmpty else { return }
        data.withUnsafeBytes { raw in
            if let base = raw.baseAddress?.assumingMemoryBound(to: UInt8.self) {
                viewport_apply_sidecar_bytes(h, base, UInt(data.count))
            }
        }
    }

    func sendCommand(_ command: UInt32) {
        guard let h = viewportHandle else { return }
        viewport_send_command(h, command)
    }

    func setTheme(_ name: String) {
        guard let h = viewportHandle else { return }
        name.withCString { cstr in
            viewport_set_theme(h, cstr)
        }
    }

    /// configures the syntax highlighter to a file extension or clears when empty.
    func setLang(_ ext: String) {
        guard let h = viewportHandle else { return }
        ext.withCString { cstr in
            viewport_set_lang(h, cstr)
        }
    }

    func setLineIndicator(_ mode: String) {
        guard let h = viewportHandle else { return }
        mode.withCString { cstr in
            viewport_set_line_indicator(h, cstr)
        }
    }

    func setGutterRainbow(_ enabled: Bool) {
        guard let h = viewportHandle else { return }
        viewport_set_gutter_rainbow(h, enabled)
    }

    func setAutoPairFlags(_ flags: UInt32) {
        guard let h = viewportHandle else { return }
        viewport_set_auto_pair_flags(h, flags)
    }

    /// Returns 0 = Live, 1 = Editor, 2 = View.
    func renderMode() -> UInt32 {
        guard let h = viewportHandle else { return 0 }
        return viewport_render_mode(h)
    }

    /// Returns 0 = Free, 1 = Relative, 2 = Anchored.
    func layoutMode() -> UInt32 {
        guard let h = viewportHandle else { return 0 }
        return viewport_layout_mode(h)
    }

    func snapping() -> Bool {
        guard let h = viewportHandle else { return false }
        return viewport_snapping(h)
    }

    func setSettingsView(themeMode: String, lineIndicator: String, gutterRainbow: Bool, autoSaveDir: String, unsavedOnQuit: String) {
        guard let h = viewportHandle else { return }
        themeMode.withCString { t in
            lineIndicator.withCString { l in
                autoSaveDir.withCString { d in
                    unsavedOnQuit.withCString { q in
                        viewport_set_settings_view(h, t, l, gutterRainbow, d, q)
                    }
                }
            }
        }
    }

    func setReview(position: Int, count: Int, saved: Bool) {
        guard let h = viewportHandle else { return }
        viewport_set_review(h, UInt(position), UInt(count), saved)
    }

    func takeShellAction() -> String? {
        guard let h = viewportHandle else { return nil }
        guard let cstr = viewport_take_shell_action(h) else { return nil }
        let s = String(cString: cstr)
        viewport_free_string(cstr)
        return s
    }

    // MARK: - Disk conflict

    func openConflict(_ conflict: AppState.Conflict) {
        if isTornDown { return }
        guard let h = viewportHandle else { return }
        conflict.base.withCString { b in
            conflict.acord.withCString { a in
                conflict.disk.withCString { d in
                    viewport_open_conflict(h, b, a, d)
                }
            }
        }
    }

    func settleConflict(refused: String?) {
        if isTornDown { return }
        guard let h = viewportHandle else { return }
        guard let refused = refused else {
            viewport_settle_conflict(h, nil)
            return
        }
        refused.withCString { viewport_settle_conflict(h, $0) }
    }

    var hasConflict: Bool {
        if isTornDown { return false }
        guard let h = viewportHandle else { return false }
        return viewport_has_conflict(h)
    }
}

import AppKit

class IcedBrowserView: NSView {
    private(set) var browserHandle: OpaquePointer?
    private var frameLink: CADisplayLink?
    private var isTornDown = false
    private let notesDir: String
    var onOpenPath: ((String) -> Void)?
    var onMoved: ((String, String) -> Void)?

    init(frame: NSRect, notesDir: String) {
        self.notesDir = notesDir
        super.init(frame: frame)
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) not used") }

    override var isFlipped: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil && browserHandle == nil && !isTornDown {
            createBrowser()
            startDisplayLink()
            window?.makeFirstResponder(self)
        } else if window == nil {
            teardown()
        }
    }

    private func createBrowser() {
        let scale = Float(window?.backingScaleFactor ?? 2.0)
        let w = Float(bounds.width)
        let h = Float(bounds.height)
        let nsviewPtr = Unmanaged.passUnretained(self).toOpaque()
        notesDir.withCString { cstr in
            browserHandle = browser_create(nsviewPtr, w, h, scale, cstr)
        }
    }

    func teardown() {
        if isTornDown { return }
        isTornDown = true
        stopDisplayLink()
        if let h = browserHandle {
            browser_destroy(h)
            browserHandle = nil
        }
    }

    deinit { teardown() }

    private func startDisplayLink() {
        guard frameLink == nil else { return }
        let link = displayLink(target: self, selector: #selector(renderFrame))
        link.add(to: .main, forMode: .common)
        frameLink = link
    }

    private func stopDisplayLink() {
        frameLink?.invalidate()
        frameLink = nil
    }

    @objc private func renderFrame() {
        if isTornDown { return }
        guard let h = browserHandle else { return }
        browser_render(h)
        let movedCount = browser_moved_count(h)
        if movedCount > 0 {
            for i in 0..<movedCount {
                let from = IcedBrowserView.takeString(browser_moved_item(h, i, false))
                let to = IcedBrowserView.takeString(browser_moved_item(h, i, true))
                if let from, let to {
                    onMoved?(from, to)
                }
            }
            browser_clear_moved(h)
        }
        if let cstr = browser_take_pending_open(h) {
            let path = String(cString: cstr)
            viewport_free_string(cstr)
            onOpenPath?(path)
        }
        let copyCount = browser_pending_copy_count(h)
        if copyCount > 0 {
            var items: [String] = []
            for i in 0..<copyCount {
                if let c = browser_pending_copy_item(h, i) {
                    items.append(String(cString: c))
                    viewport_free_string(c)
                }
            }
            browser_clear_pending_copy(h)
            stageClipboardWrites(items)
        }
    }

    /// spacing between staged pasteboard writes so a history manager records each.
    private static let clipStaggerSeconds: TimeInterval = 0.6

    /// schedules each queued document onto the pasteboard at a fixed spacing, the joined whole last.
    private func stageClipboardWrites(_ items: [String]) {
        guard !items.isEmpty else { return }
        let pb = NSPasteboard.general
        for (i, s) in items.enumerated() {
            let delay = Double(i) * IcedBrowserView.clipStaggerSeconds
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                pb.clearContents()
                pb.setString(s, forType: .string)
            }
        }
    }

    private static func takeString(_ cstr: UnsafeMutablePointer<CChar>?) -> String? {
        guard let cstr else { return nil }
        let string = String(cString: cstr)
        viewport_free_string(cstr)
        return string
    }

    static func followedPath(_ path: String, from: String, to: String) -> String? {
        takeString(path.withCString { p in from.withCString { f in to.withCString { t in browser_followed_path(p, f, t) } } })
    }

    func refresh() {
        guard let h = browserHandle else { return }
        browser_refresh(h)
    }

    /// forwards a numeric command to the browser FFI.
    func sendCommand(_ command: UInt32) {
        guard let h = browserHandle else { return }
        browser_send_command(h, command)
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        resizeBrowser()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        resizeBrowser()
    }

    private func resizeBrowser() {
        guard let h = browserHandle else { return }
        let scale = Float(window?.backingScaleFactor ?? 2.0)
        browser_resize(h, Float(bounds.width), Float(bounds.height), scale)
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 0, true)
    }

    override func mouseUp(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 0, false)
    }

    override func mouseMoved(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 255, false)
    }

    override func mouseDragged(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 255, false)
    }

    override func rightMouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 1, true)
    }

    override func rightMouseUp(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let pt = convert(event.locationInWindow, from: nil)
        browser_mouse_event(h, Float(pt.x), Float(pt.y), 1, false)
    }

    override func scrollWheel(with event: NSEvent) {
        guard let h = browserHandle else { return }
        browser_scroll_event(h, Float(event.scrollingDeltaX), Float(event.scrollingDeltaY))
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard let h = browserHandle else { return super.performKeyEquivalent(with: event) }
        let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let editing = ["a", "c", "v", "x"]
        if mods == .command, let key = event.charactersIgnoringModifiers?.lowercased(), editing.contains(key) {
            let text = event.characters ?? "c"
            text.withCString { cstr in
                browser_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), true, cstr)
            }
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func keyDown(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let text = event.characters ?? ""
        text.withCString { cstr in
            browser_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), true, cstr)
        }
    }

    override func keyUp(with event: NSEvent) {
        guard let h = browserHandle else { return }
        let text = event.characters ?? ""
        text.withCString { cstr in
            browser_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), false, cstr)
        }
    }

    override func flagsChanged(with event: NSEvent) {
        guard let h = browserHandle else { return }
        browser_key_event(h, UInt32(event.keyCode), UInt32(event.modifierFlags.rawValue), true, nil)
    }
}

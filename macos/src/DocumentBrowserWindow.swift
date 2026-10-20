import Cocoa

class DocumentBrowserController {
    static var shared: DocumentBrowserController?

    let window: NSWindow
    private let view: IcedBrowserView

    /// forwards the picked note path to the caller.
    private let onOpenPath: (String) -> Void

    init(onOpenPath: @escaping (String) -> Void, onMoved: @escaping (String, String) -> Void) {
        self.onOpenPath = onOpenPath
        let dir = ConfigManager.shared.autoSaveDirectory
        let frame = NSRect(x: 0, y: 0, width: 900, height: 650)
        view = IcedBrowserView(frame: frame, notesDir: dir)
        view.autoresizingMask = [.width, .height]

        window = NSWindow(
            contentRect: frame,
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Documents"
        window.backgroundColor = Theme.current.base
        window.setFrameAutosaveName("AcordBrowser")
        window.center()
        window.isReleasedWhenClosed = false

        view.onOpenPath = { [weak self] path in
            guard let self = self else { return }
            DispatchQueue.main.async {
                self.onOpenPath(path)
                self.window.orderOut(nil)
            }
        }
        view.onMoved = onMoved
    }

    func toggle() {
        if window.isVisible {
            window.orderOut(nil)
        } else {
            if window.contentView !== view {
                window.contentView = view
            } else {
                view.refresh()
            }
            window.makeKeyAndOrderFront(nil)
        }
    }

    var isKeyWindow: Bool { window.isKeyWindow }

    /// forwards a numeric command to the embedded browser view.
    func sendCommand(_ command: UInt32) {
        view.sendCommand(command)
    }
}

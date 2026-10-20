import Cocoa
import Combine
import SwiftUI
import UniformTypeIdentifiers

extension Notification.Name {
    static let newNoteSeeded = Notification.Name("newNoteSeeded")
    static let settingsChanged = Notification.Name("settingsChanged")
}

func applyThemeAppearance() {
    let mode = ConfigManager.shared.themeMode
    switch mode {
    case "dark":
        NSApp.appearance = NSAppearance(named: .darkAqua)
    case "light":
        NSApp.appearance = NSAppearance(named: .aqua)
    default:
        NSApp.appearance = nil
    }
}

class AppDelegate: NSObject, NSApplicationDelegate, NSMenuItemValidation {
    private var editorWindows: [EditorWindow] = []
    private var pendingOpenURLs: [URL] = []
    private var didFinishLaunching = false
    private var windowCloseObservers: [NSObjectProtocol] = []
    private var held: [EditorWindow] = []
    private var review: [EditorWindow] = []
    private var reviewIndex = 0
    private var reviewSaved: Set<ObjectIdentifier> = []
    private var reviewFrame: NSRect = .zero
    private var discardingUnsaved = false

    func applicationDidFinishLaunching(_ notification: Notification) {
        Theme.registerBundledFonts()
        _ = ConfigManager.shared
        applyThemeAppearance()
        setupMenuBar()

        DocumentBrowserController.shared = DocumentBrowserController(
            onOpenPath: { [weak self] path in
                self?.openInActiveEditor(URL(fileURLWithPath: path))
            },
            onMoved: { [weak self] from, to in
                self?.editorWindows.forEach { $0.followMove(from: from, to: to) }
            }
        )

        // first URL loads into the main window, extras spawn new ones.
        let urls = pendingOpenURLs
        pendingOpenURLs = []
        let initialURL = urls.first
        spawnEditorWindow(loadingURL: initialURL, isMain: true)
        for url in urls.dropFirst() {
            spawnEditorWindow(loadingURL: url, isMain: false)
        }

        didFinishLaunching = true
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        if didFinishLaunching {
            for url in urls {
                openInNewWindow(url)
            }
        } else {
            pendingOpenURLs.append(contentsOf: urls)
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        return true
    }

    /// releases every viewport's GPU resources before AppKit deallocates the window graph.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let discarding = discardingUnsaved
        discardingUnsaved = false
        if let conflicted = editorWindows.first(where: { $0.viewport.hasConflict }) {
            show(conflicted)
            return .terminateCancel
        }
        let unsaved = editorWindows.filter { $0.hasUnsavedFile() }
        let policy = discarding ? "discard" : ConfigManager.shared.unsavedOnQuit
        if !unsaved.isEmpty {
            switch policy {
            case "save":
                guard save(unsaved) else { return .terminateCancel }
            case "discard":
                break
            default:
                ask(unsaved)
                return .terminateCancel
            }
        }
        for editor in editorWindows where !(policy == "discard" && unsaved.contains { $0 === editor }) {
            guard editor.appState.saveOnClose() else {
                show(editor)
                return .terminateCancel
            }
        }
        for editor in editorWindows {
            editor.teardown()
        }
        editorWindows.removeAll()
        for observer in windowCloseObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        windowCloseObservers.removeAll()
        return .terminateNow
    }

    // MARK: - Window management

    private func spawnEditorWindow(loadingURL url: URL?, isMain: Bool) {
        let autosaveName = isMain ? "AcordMainWindow" : nil
        let editor = EditorWindow(frameAutosaveName: autosaveName)
        editorWindows.append(editor)

        let observer = NotificationCenter.default.addObserver(
            forName: NSWindow.willCloseNotification,
            object: editor.window,
            queue: .main
        ) { [weak self, weak editor] _ in
            guard let self = self, let editor = editor else { return }
            self.handleEditorWindowClose(editor)
        }
        windowCloseObservers.append(observer)
        editor.onHold = { [weak self] editor in self?.hold(editor) }
        editor.onReview = { [weak self] editor, step in self?.reviewStep(editor, step) }
        editor.onEdited = { [weak self] editor in self?.edited(editor) }

        if let url = url {
            editor.loadFromURL(url)
        }
        refreshHeld()
    }

    /// opens a URL in a new editor window.
    func openInNewWindow(_ url: URL) {
        spawnEditorWindow(loadingURL: url, isMain: false)
    }

    /// opens a URL in the frontmost editor window, spawning one when none exist.
    func openInActiveEditor(_ url: URL) {
        guard let target = frontmostEditor(), !target.hasUnsavedFile() else {
            spawnEditorWindow(loadingURL: url, isMain: false)
            return
        }
        target.window.makeKeyAndOrderFront(nil)
        target.loadFromURL(url)
    }

    private func handleEditorWindowClose(_ editor: EditorWindow) {
        editor.teardown()
        editorWindows.removeAll { $0 === editor }
        held.removeAll { $0 === editor }
        review.removeAll { $0 === editor }
        refreshHeld()
    }

    private func hold(_ editor: EditorWindow) {
        editor.hide()
        if !held.contains(where: { $0 === editor }) {
            held.append(editor)
        }
        if review.contains(where: { $0 === editor }) {
            review.removeAll { $0 === editor }
            reviewIndex = min(reviewIndex, max(review.count - 1, 0))
            showReview()
        }
        refreshHeld()
        if !NSApp.windows.contains(where: { $0.isVisible }) {
            DispatchQueue.main.async { NSApp.terminate(nil) }
        }
    }

    private func show(_ editor: EditorWindow) {
        held.removeAll { $0 === editor }
        editor.show()
        refreshHeld()
    }

    private func refreshHeld() {
        let items: [(name: String, reopen: () -> Void)] = held.map { editor in
            (name: editor.appState.fileName, reopen: { [weak self, weak editor] in
                guard let self, let editor else { return }
                self.show(editor)
            })
        }
        for editor in editorWindows where !editor.isHeld {
            editor.titleBarView?.setHeld(items)
        }
    }

    private func save(_ editors: [EditorWindow]) -> Bool {
        for editor in editors {
            editor.syncTextFromViewport()
            guard editor.appState.saveNote() else {
                show(editor)
                return false
            }
        }
        return true
    }

    private func ask(_ unsaved: [EditorWindow]) {
        let shown = unsaved.first(where: { $0.window.isKeyWindow }) ?? unsaved.first(where: { !$0.isHeld }) ?? unsaved[0]
        show(shown)
        let others = unsaved.count - 1
        let alert = NSAlert()
        alert.messageText = "\(shown.appState.fileName) has unsaved changes."
        let titles: [String]
        switch others {
        case 0:
            titles = ["Save and quit", "Quit without saving", "Cancel"]
        default:
            alert.informativeText = others == 1
                ? "1 other file has unsaved changes."
                : "\(others) other files have unsaved changes."
            titles = ["Save all and quit", "Save (\(others))", "Review mode", "Quit without saving", "Cancel"]
        }
        for title in titles {
            alert.addButton(withTitle: title)
        }
        alert.beginSheetModal(for: shown.window) { [weak self] response in
            self?.answer(response, shown: shown, unsaved: unsaved)
        }
    }

    private func answer(_ response: NSApplication.ModalResponse, shown: EditorWindow, unsaved: [EditorWindow]) {
        let choice = response.rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
        let others = unsaved.filter { $0 !== shown }
        switch (others.isEmpty, choice) {
        case (true, 0):
            if save([shown]) { NSApp.terminate(nil) }
        case (true, 1), (false, 3):
            discardingUnsaved = true
            NSApp.terminate(nil)
        case (false, 0):
            if save(unsaved) { NSApp.terminate(nil) }
        case (false, 1):
            guard save([shown]) else { return }
            let remaining = others.filter { $0.hasUnsavedFile() }
            guard let next = remaining.first else {
                NSApp.terminate(nil)
                return
            }
            show(next)
            shown.window.close()
            ask(remaining)
        case (false, 2):
            startReview(unsaved, from: shown)
        default:
            break
        }
    }

    private func startReview(_ unsaved: [EditorWindow], from shown: EditorWindow) {
        review = unsaved
        reviewIndex = unsaved.firstIndex { $0 === shown } ?? 0
        reviewSaved = []
        reviewFrame = shown.window.frame
        held.removeAll { editor in unsaved.contains { $0 === editor } }
        showReview()
        refreshHeld()
    }

    private func showReview() {
        guard review.indices.contains(reviewIndex) else { return }
        let current = review[reviewIndex]
        current.window.setFrame(reviewFrame, display: true)
        current.show()
        for (index, editor) in review.enumerated() {
            editor.viewport.setReview(position: index, count: review.count, saved: reviewSaved.contains(ObjectIdentifier(editor)))
            if index != reviewIndex {
                editor.hide()
            }
        }
    }

    private func reviewStep(_ editor: EditorWindow, _ step: String) {
        guard review.contains(where: { $0 === editor }) else { return }
        switch step {
        case "previous":
            reviewIndex = max(reviewIndex - 1, 0)
            showReview()
        case "next":
            reviewIndex = min(reviewIndex + 1, review.count - 1)
            showReview()
        case "save":
            editor.syncTextFromViewport()
            guard editor.appState.saveNote() else { return }
            reviewSaved.insert(ObjectIdentifier(editor))
            showReview()
        case "close":
            guard !editor.hasUnsavedFile() else {
                reviewSaved.remove(ObjectIdentifier(editor))
                showReview()
                return
            }
            leaveReview(editor)
        case "discard":
            confirmDiscard(editor)
        default:
            break
        }
    }

    private func confirmDiscard(_ editor: EditorWindow) {
        let alert = NSAlert()
        alert.messageText = "Discard the changes to \(editor.appState.fileName)?"
        alert.addButton(withTitle: "Okay")
        alert.addButton(withTitle: "Cancel")
        alert.beginSheetModal(for: editor.window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.leaveReview(editor)
        }
    }

    private func leaveReview(_ editor: EditorWindow) {
        review.removeAll { $0 === editor }
        reviewSaved.remove(ObjectIdentifier(editor))
        guard !review.isEmpty else {
            editor.window.close()
            NSApp.terminate(nil)
            return
        }
        reviewIndex = min(reviewIndex, review.count - 1)
        showReview()
        editor.window.close()
    }

    private func edited(_ editor: EditorWindow) {
        guard reviewSaved.contains(ObjectIdentifier(editor)), editor.hasUnsavedFile() else { return }
        reviewSaved.remove(ObjectIdentifier(editor))
        showReview()
    }

    /// returns the topmost editor window in z-order, falling back to the first in the list.
    private func frontmostEditor() -> EditorWindow? {
        for w in NSApp.orderedWindows where w.isVisible {
            if let editor = editorWindows.first(where: { $0.window === w }) {
                return editor
            }
        }
        return editorWindows.first { !$0.isHeld }
    }

    // MARK: - Menu bar

    private func setupMenuBar() {
        let mainMenu = NSMenu()

        mainMenu.addItem(buildAppMenu())
        mainMenu.addItem(buildFileMenu())
        mainMenu.addItem(buildEditMenu())
        mainMenu.addItem(buildRenderMenu())
        mainMenu.addItem(buildModeMenu())
        mainMenu.addItem(buildViewMenu())
        mainMenu.addItem(buildWindowMenu())

        NSApp.mainMenu = mainMenu
    }

    private func buildAppMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu()
        menu.addItem(withTitle: "About Acord", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        menu.addItem(.separator())
        let settingsItem = NSMenuItem(title: "Settings...", action: #selector(openSettings), keyEquivalent: ",")
        settingsItem.target = self
        menu.addItem(settingsItem)
        menu.addItem(.separator())
        menu.addItem(withTitle: "Quit Acord", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        item.submenu = menu
        return item
    }

    private func buildFileMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "File")

        let newWindowItem = NSMenuItem(title: "New Window", action: #selector(newWindow), keyEquivalent: "n")
        newWindowItem.target = self
        menu.addItem(newWindowItem)

        let newNoteItem = NSMenuItem(title: "New Note", action: #selector(newNote), keyEquivalent: "N")
        newNoteItem.keyEquivalentModifierMask = [.command, .shift]
        newNoteItem.target = self
        menu.addItem(newNoteItem)

        let openItem = NSMenuItem(title: "Open...", action: #selector(openNote), keyEquivalent: "o")
        openItem.target = self
        menu.addItem(openItem)

        menu.addItem(.separator())

        let saveItem = NSMenuItem(title: "Save", action: #selector(saveNote), keyEquivalent: "s")
        saveItem.target = self
        menu.addItem(saveItem)

        let saveAsItem = NSMenuItem(title: "Save As...", action: #selector(saveNoteAs), keyEquivalent: "S")
        saveAsItem.target = self
        menu.addItem(saveAsItem)

        menu.addItem(.separator())

        let printItem = NSMenuItem(title: "Print...", action: #selector(printNote), keyEquivalent: "p")
        printItem.target = self
        menu.addItem(printItem)

        menu.addItem(.separator())

        let openStorageItem = NSMenuItem(title: "Open Storage Directory", action: #selector(openStorageDirectory), keyEquivalent: "")
        openStorageItem.target = self
        menu.addItem(openStorageItem)

        item.submenu = menu
        return item
    }

    private func buildEditMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "Edit")
        menu.addItem(withTitle: "Undo", action: Selector(("undo:")), keyEquivalent: "z")
        menu.addItem(withTitle: "Redo", action: Selector(("redo:")), keyEquivalent: "Z")
        menu.addItem(.separator())
        menu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        menu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        menu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        menu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        menu.addItem(.separator())

        let boldItem = NSMenuItem(title: "Bold", action: #selector(boldSelection), keyEquivalent: "b")
        boldItem.target = self
        menu.addItem(boldItem)

        let italicItem = NSMenuItem(title: "Italic", action: #selector(italicizeSelection), keyEquivalent: "i")
        italicItem.target = self
        menu.addItem(italicItem)

        menu.addItem(.separator())

        let tableItem = NSMenuItem(title: "Insert Table", action: #selector(insertTable), keyEquivalent: "t")
        tableItem.target = self
        menu.addItem(tableItem)

        let evalItem = NSMenuItem(title: "Smart Eval", action: #selector(smartEval), keyEquivalent: "e")
        evalItem.target = self
        menu.addItem(evalItem)

        menu.addItem(.separator())

        let findItem = NSMenuItem(title: "Find...", action: #selector(NSTextView.performFindPanelAction(_:)), keyEquivalent: "f")
        findItem.tag = Int(NSTextFinder.Action.showFindInterface.rawValue)
        menu.addItem(findItem)

        menu.addItem(.separator())

        let formatItem = NSMenuItem(title: "Format Document", action: #selector(formatDocument), keyEquivalent: "F")
        formatItem.keyEquivalentModifierMask = [.command, .shift]
        formatItem.target = self
        menu.addItem(formatItem)

        menu.addItem(.separator())
        menu.addItem(buildAutoPairMenu())

        item.submenu = menu
        return item
    }

    private func buildAutoPairMenu() -> NSMenuItem {
        let item = NSMenuItem(title: "Auto Pair", action: nil, keyEquivalent: "")
        let menu = NSMenu(title: "Auto Pair")
        let pairs: [(String, UInt32)] = [
            ("Parens ( )", 1),
            ("Brackets [ ]", 2),
            ("Braces { }", 4),
            ("Single quotes ' '", 8),
            ("Double quotes \" \"", 16),
            ("Backticks ` `", 32),
        ]
        let flags = ConfigManager.shared.autoPairFlags
        for (label, bit) in pairs {
            let mi = NSMenuItem(title: label, action: #selector(toggleAutoPair(_:)), keyEquivalent: "")
            mi.target = self
            mi.tag = Int(bit)
            mi.state = (flags & bit) != 0 ? .on : .off
            menu.addItem(mi)
        }
        item.submenu = menu
        return item
    }

    @objc private func toggleAutoPair(_ sender: NSMenuItem) {
        let bit = UInt32(sender.tag)
        var flags = ConfigManager.shared.autoPairFlags
        flags ^= bit
        ConfigManager.shared.autoPairFlags = flags
        sender.state = (flags & bit) != 0 ? .on : .off
        for editor in editorWindows {
            editor.viewport.setAutoPairFlags(flags)
        }
    }

    private func buildRenderMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "Render")

        let modesHeader = NSMenuItem(title: "Modes", action: nil, keyEquivalent: "")
        modesHeader.isEnabled = false
        menu.addItem(modesHeader)

        let liveItem = NSMenuItem(title: "Live", action: #selector(setLiveMode), keyEquivalent: "")
        liveItem.target = self
        menu.addItem(liveItem)

        let editorItem = NSMenuItem(title: "Editor", action: #selector(setEditorMode), keyEquivalent: "")
        editorItem.target = self
        menu.addItem(editorItem)

        let viewItem = NSMenuItem(title: "View", action: #selector(setViewMode), keyEquivalent: "")
        viewItem.target = self
        menu.addItem(viewItem)

        item.submenu = menu
        return item
    }

    private func buildModeMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "Mode")

        let freeItem = NSMenuItem(title: "Free", action: #selector(setLayoutModeFree), keyEquivalent: "")
        freeItem.target = self
        menu.addItem(freeItem)

        let relativeItem = NSMenuItem(title: "Relative", action: #selector(setLayoutModeRelative), keyEquivalent: "")
        relativeItem.target = self
        menu.addItem(relativeItem)

        let anchoredItem = NSMenuItem(title: "Anchored", action: #selector(setLayoutModeAnchored), keyEquivalent: "")
        anchoredItem.target = self
        menu.addItem(anchoredItem)

        menu.addItem(.separator())

        let snappingItem = NSMenuItem(title: "Snapping", action: #selector(toggleSnapping), keyEquivalent: "")
        snappingItem.target = self
        menu.addItem(snappingItem)

        item.submenu = menu
        return item
    }

    private func buildViewMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "View")
        let toggleItem = NSMenuItem(title: "Document Browser", action: #selector(toggleBrowser), keyEquivalent: "b")
        toggleItem.keyEquivalentModifierMask = .control
        toggleItem.target = self
        menu.addItem(toggleItem)

        menu.addItem(.separator())

        let zoomInItem = NSMenuItem(title: "Zoom In", action: #selector(zoomIn), keyEquivalent: "=")
        zoomInItem.target = self
        menu.addItem(zoomInItem)

        let zoomOutItem = NSMenuItem(title: "Zoom Out", action: #selector(zoomOut), keyEquivalent: "-")
        zoomOutItem.target = self
        menu.addItem(zoomOutItem)

        let actualSizeItem = NSMenuItem(title: "Actual Size", action: #selector(zoomReset), keyEquivalent: "0")
        actualSizeItem.target = self
        menu.addItem(actualSizeItem)

        item.submenu = menu
        return item
    }

    private func buildWindowMenu() -> NSMenuItem {
        let item = NSMenuItem()
        let menu = NSMenu(title: "Window")
        menu.addItem(withTitle: "Minimize", action: #selector(NSWindow.miniaturize(_:)), keyEquivalent: "m")
        menu.addItem(withTitle: "Zoom", action: #selector(NSWindow.zoom(_:)), keyEquivalent: "")
        item.submenu = menu
        NSApp.windowsMenu = menu
        return item
    }

    // MARK: - Actions

    @objc private func newNote() {
        frontmostEditor()?.newNote()
    }

    @objc private func newWindow() {
        if let browser = DocumentBrowserController.shared, browser.isKeyWindow {
            browser.sendCommand(10)
            return
        }
        spawnEditorWindow(loadingURL: nil, isMain: false)
    }

    @objc private func openStorageDirectory() {
        let dir = ConfigManager.shared.autoSaveDirectory
        let url = URL(fileURLWithPath: dir, isDirectory: true)
        NSWorkspace.shared.open(url)
    }

    @objc private func boldSelection() {
        frontmostEditor()?.viewport.sendCommand(1)
    }

    @objc private func italicizeSelection() {
        frontmostEditor()?.viewport.sendCommand(2)
    }

    @objc private func insertTable() {
        frontmostEditor()?.viewport.sendCommand(3)
    }

    @objc private func smartEval() {
        frontmostEditor()?.viewport.sendCommand(4)
    }

    @objc private func openNote() {
        frontmostEditor()?.openNotePanel()
    }

    @objc private func saveNote() {
        frontmostEditor()?.saveNote()
    }

    @objc private func saveNoteAs() {
        frontmostEditor()?.saveNoteAs()
    }

    @objc private func printNote() {
        frontmostEditor()?.printNote()
    }

    @objc private func formatDocument() {
        frontmostEditor()?.viewport.sendCommand(10)
    }

    @objc private func openSettings() {
        guard let editor = frontmostEditor() else { return }
        editor.syncSettingsToViewport()
        editor.viewport.sendCommand(16)
    }

    @objc private func setLiveMode() {
        frontmostEditor()?.viewport.sendCommand(11)
    }

    @objc private func setEditorMode() {
        frontmostEditor()?.viewport.sendCommand(12)
    }

    @objc private func setViewMode() {
        frontmostEditor()?.viewport.sendCommand(13)
    }

    @objc private func setLayoutModeFree() {
        frontmostEditor()?.viewport.sendCommand(17)
    }

    @objc private func setLayoutModeRelative() {
        frontmostEditor()?.viewport.sendCommand(18)
    }

    @objc private func setLayoutModeAnchored() {
        frontmostEditor()?.viewport.sendCommand(19)
    }

    @objc private func toggleSnapping() {
        frontmostEditor()?.viewport.sendCommand(20)
    }

    @objc private func toggleBrowser() {
        DocumentBrowserController.shared?.toggle()
    }

    @objc private func zoomIn() {
        if let browser = DocumentBrowserController.shared, browser.isKeyWindow {
            browser.sendCommand(7)
            return
        }
        ConfigManager.shared.zoomLevel += 1
        NotificationCenter.default.post(name: .settingsChanged, object: nil)
    }

    @objc private func zoomOut() {
        if let browser = DocumentBrowserController.shared, browser.isKeyWindow {
            browser.sendCommand(8)
            return
        }
        let current = ConfigManager.shared.zoomLevel
        if 11 + current > 8 {
            ConfigManager.shared.zoomLevel -= 1
            NotificationCenter.default.post(name: .settingsChanged, object: nil)
        }
    }

    @objc private func zoomReset() {
        if let browser = DocumentBrowserController.shared, browser.isKeyWindow {
            browser.sendCommand(9)
            return
        }
        ConfigManager.shared.zoomLevel = 0
        NotificationCenter.default.post(name: .settingsChanged, object: nil)
    }

    // MARK: - Menu validation

    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        let editor = frontmostEditor()
        let mode = editor?.viewport.renderMode() ?? 0
        let layout = editor?.viewport.layoutMode() ?? 0
        switch menuItem.action {
        case #selector(setLiveMode):
            menuItem.state = mode == 0 ? .on : .off
        case #selector(setEditorMode):
            menuItem.state = mode == 1 ? .on : .off
        case #selector(setViewMode):
            menuItem.state = mode == 2 ? .on : .off
        case #selector(setLayoutModeFree):
            menuItem.state = layout == 0 ? .on : .off
        case #selector(setLayoutModeRelative):
            menuItem.state = layout == 1 ? .on : .off
        case #selector(setLayoutModeAnchored):
            menuItem.state = layout == 2 ? .on : .off
        case #selector(toggleSnapping):
            menuItem.state = (editor?.viewport.snapping() ?? false) ? .on : .off
        default:
            break
        }
        return true
    }

    // MARK: - File-format helpers

    static let supportedContentTypes: [UTType] = {
        let extensions = [
            "md", "markdown", "mdown",
            "csv", "json", "toml", "yaml", "yml", "xml", "svg",
            "rs", "c", "cpp", "cc", "cxx", "h", "hpp", "hxx",
            "js", "jsx", "ts", "tsx",
            "html", "htm", "css", "scss", "less",
            "py", "go", "rb", "php", "lua",
            "sh", "bash", "zsh", "fish",
            "java", "kt", "kts", "swift", "zig", "sql",
            "mk", "ini", "cfg", "conf", "env",
            "lock", "txt", "text", "log"
        ]
        var types: [UTType] = [.plainText]
        for ext in extensions {
            if let t = UTType(filenameExtension: ext) {
                types.append(t)
            }
        }
        return Array(Set(types))
    }()

    static func extensionForFormat(_ format: FileFormat) -> String {
        switch format {
        case .markdown: return "md"
        case .csv: return "csv"
        case .json: return "json"
        case .toml: return "toml"
        case .yaml: return "yaml"
        case .xml: return "xml"
        case .svg: return "svg"
        case .rust: return "rs"
        case .c: return "c"
        case .cpp: return "cpp"
        case .objc: return "m"
        case .javascript: return "js"
        case .typescript: return "ts"
        case .jsx: return "jsx"
        case .tsx: return "tsx"
        case .html: return "html"
        case .css: return "css"
        case .scss: return "scss"
        case .less: return "less"
        case .python: return "py"
        case .go: return "go"
        case .ruby: return "rb"
        case .php: return "php"
        case .lua: return "lua"
        case .shell: return "sh"
        case .java: return "java"
        case .kotlin: return "kt"
        case .swift: return "swift"
        case .zig: return "zig"
        case .sql: return "sql"
        case .makefile: return "mk"
        case .dockerfile: return "Dockerfile"
        case .config: return "conf"
        case .lock: return "lock"
        case .plainText, .unknown: return "txt"
        }
    }
}

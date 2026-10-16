import Foundation
import Combine

enum FileFormat: String, CaseIterable {
    case markdown, csv, json, toml, yaml, xml, svg
    case rust, c, cpp, objc
    case javascript, typescript, jsx, tsx
    case html, css, scss, less
    case python, go, ruby, php, lua
    case shell, java, kotlin, swift, zig, sql
    case makefile, dockerfile
    case config, lock, plainText
    case unknown

    static func from(extension ext: String) -> FileFormat {
        switch ext.lowercased() {
        case "md", "markdown", "mdown": return .markdown
        case "csv": return .csv
        case "json": return .json
        case "toml": return .toml
        case "yaml", "yml": return .yaml
        case "xml": return .xml
        case "svg": return .svg
        case "rs": return .rust
        case "c": return .c
        case "cpp", "cc", "cxx": return .cpp
        case "h", "hpp", "hxx": return .cpp
        case "m": return .objc
        case "js": return .javascript
        case "jsx": return .jsx
        case "ts": return .typescript
        case "tsx": return .tsx
        case "html", "htm": return .html
        case "css": return .css
        case "scss": return .scss
        case "less": return .less
        case "py": return .python
        case "go": return .go
        case "rb": return .ruby
        case "php": return .php
        case "lua": return .lua
        case "sh", "bash", "zsh", "fish": return .shell
        case "java": return .java
        case "kt", "kts": return .kotlin
        case "swift": return .swift
        case "zig": return .zig
        case "sql": return .sql
        case "mk": return .makefile
        case "ini", "cfg", "conf", "env": return .config
        case "lock": return .lock
        case "txt", "text", "log": return .plainText
        default: return .unknown
        }
    }

    static func from(filename: String) -> FileFormat {
        let lower = filename.lowercased()
        if lower == "makefile" { return .makefile }
        if lower == "dockerfile" { return .dockerfile }
        let ext = (filename as NSString).pathExtension
        if ext.isEmpty { return .unknown }
        return from(extension: ext)
    }

    var isCode: Bool {
        switch self {
        case .rust, .c, .cpp, .objc, .javascript, .typescript, .jsx, .tsx,
             .html, .css, .scss, .less, .python, .go, .ruby, .php, .lua,
             .shell, .java, .kotlin, .swift, .zig, .sql, .makefile, .dockerfile,
             .json, .toml, .yaml, .xml, .svg:
            return true
        default:
            return false
        }
    }

    var isMarkdown: Bool { self == .markdown }
    var isCSV: Bool { self == .csv }

    var treeSitterLang: String? {
        switch self {
        case .rust: return "rust"
        case .c: return "c"
        case .cpp: return "cpp"
        case .javascript: return "javascript"
        case .jsx: return "jsx"
        case .typescript: return "typescript"
        case .tsx: return "tsx"
        case .python: return "python"
        case .go: return "go"
        case .ruby: return "ruby"
        case .php: return "php"
        case .lua: return "lua"
        case .shell: return "bash"
        case .java: return "java"
        case .kotlin: return "kotlin"
        case .swift: return "swift"
        case .zig: return "zig"
        case .sql: return "sql"
        case .html: return "html"
        case .css, .scss, .less: return "css"
        case .json: return "json"
        case .toml: return "toml"
        case .yaml: return "yaml"
        case .makefile: return "make"
        case .dockerfile: return "dockerfile"
        default: return nil
        }
    }
}

class AppState: ObservableObject {
    @Published var documentText: String = "" {
        didSet {
            if documentText != oldValue {
                modified = true
                bridge.setText(currentNoteID, text: documentText)
                scheduleAutoSave()
            }
        }
    }
    @Published var evalResults: [Int: EvalEntry] = [:]
    @Published var noteList: [NoteInfo] = []
    @Published var currentNoteID: UUID
    @Published var selectedNoteIDs: Set<UUID> = []
    @Published var modified: Bool = false
    @Published var currentFileURL: URL? = nil
    @Published var currentFileFormat: FileFormat = .markdown

    private let bridge = RustBridge.shared
    private var autoSaveTimer: DispatchSourceTimer?
    private var autoSaveDirty = false
    private var autoSaveCoolingDown = false
    private let autoSaveQueue = DispatchQueue(label: "com.acord.autosave")
    private let diskQueue = DispatchQueue(label: "com.acord.diskcheck")
    private var checkingDisk = false
    /// fires synchronously after a load/new-note swap, delivering text before the autosave timer polls.
    var onLoadedTextChanged: ((String) -> Void)?
    /// drains the document's archive zip from the viewport.
    var takeArchiveBytesFromViewport: (() -> Data?)?
    /// applies an archive zip's metadata back into the viewport.
    var applyArchiveBytesToViewport: ((Data) -> Void)?
    /// per-note autosave file path, locked on the first write to prevent keystroke-driven renames.
    private var autoSavePaths: [UUID: URL] = [:]

    struct DiskCopy: Equatable {
        let modified: Date
        let text: String
    }

    struct Conflict {
        let base: String
        let acord: String
        let disk: String
    }

    private var baseline: DiskCopy?
    private var cleanText: String?
    var onConflict: ((Conflict) -> Void)?
    var onRefused: ((String) -> Void)?

    init() {
        let id = bridge.newDocument()
        self.currentNoteID = id
        self.selectedNoteIDs = [id]
        refreshNoteList()
    }

    // MARK: - Auto-save

    private func scheduleAutoSave() {
        if autoSaveCoolingDown {
            autoSaveDirty = true
            return
        }
        performAutoSave()
    }

    private func performAutoSave() {
        guard shouldAutoSave() else { return }

        autoSaveCoolingDown = true
        autoSaveDirty = false

        let text = documentText
        let noteID = currentNoteID
        let bridge = self.bridge

        autoSaveQueue.async {
            _ = bridge.recordAutosave(noteID, text: text)
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in
                guard let self = self else { return }
                self.autoSaveCoolingDown = false
                if self.autoSaveDirty {
                    self.autoSaveDirty = false
                    self.performAutoSave()
                }
            }
        }

        bridge.setText(currentNoteID, text: documentText)
        let _ = bridge.cacheSave(currentNoteID)
        modified = false
        refreshNoteList()
    }

    private func shouldAutoSave() -> Bool {
        // gates on non-blank content to prevent phantom .md files from empty tables.
        !AppState.isEffectivelyBlank(documentText)
    }

    /// returns true for notes containing only whitespace or default empty-table scaffolding.
    static func isEffectivelyBlank(_ text: String) -> Bool {
        let body = stripSidecarArchive(text)
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return true }
        let meaningful = trimmed.components(separatedBy: "\n").filter { line in
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.isEmpty { return false }
            if !t.hasPrefix("|") { return true }
            let cells = t
                .trimmingCharacters(in: CharacterSet(charactersIn: "|"))
                .components(separatedBy: "|")
                .map { $0.trimmingCharacters(in: .whitespaces) }
            if cells.allSatisfy({ !$0.isEmpty && $0.allSatisfy { "-:".contains($0) } }) {
                return false
            }
            let isDefaultHeader = cells.enumerated().allSatisfy { (i, cell) in
                cell == "Header \(i + 1)"
            }
            if cells.allSatisfy({ $0.isEmpty }) || isDefaultHeader {
                return false
            }
            return true
        }
        return meaningful.isEmpty
    }

    private static func stripSidecarArchive(_ text: String) -> String {
        guard let marker = text.range(of: "<!-- acord-archive") else { return text }
        return String(text[..<marker.lowerBound])
    }

    private func extractTitle(from text: String) -> String {
        let firstLine = text.components(separatedBy: "\n").first?
            .trimmingCharacters(in: .whitespaces) ?? ""
        let clean = firstLine.replacingOccurrences(
            of: "^#+\\s*", with: "", options: .regularExpression
        )
        return clean.isEmpty ? "Untitled" : String(clean.prefix(60))
    }

    private func sanitizeFilename(_ name: String) -> String {
        let illegal = CharacterSet(charactersIn: "/\\:*?\"<>|")
        let parts = name.unicodeScalars.filter { !illegal.contains($0) }
        let cleaned = String(String.UnicodeScalarView(parts))
            .trimmingCharacters(in: .whitespaces)
        return cleaned.isEmpty ? UUID().uuidString : cleaned
    }

    /// resolves the autosave file URL, locking the derived filename on first call per noteID.
    private func resolveAutoSaveURL(noteID: UUID, text: String) -> URL {
        if let url = autoSavePaths[noteID] {
            return url
        }
        let dirURL = URL(fileURLWithPath: ConfigManager.shared.autoSaveDirectory)
        try? FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
        let title = extractTitle(from: text)
        let filename: String
        if title == "Untitled" {
            filename = noteID.uuidString.lowercased()
        } else {
            filename = sanitizeFilename(title)
        }
        let url = dirURL.appendingPathComponent(filename + ".md")
        autoSavePaths[noteID] = url
        return url
    }

    func bindAutoSaveURL() {
        if currentFileURL != nil { return }
        let url = resolveAutoSaveURL(noteID: currentNoteID, text: documentText)
        currentFileURL = url
        currentFileFormat = .markdown
    }

    /// byte sequence separating the markdown body from the appended raw zip.
    static let binarySentinel: Data = {
        var d = Data()
        d.append(0x0A) // \n
        d.append(0x00)
        d.append(contentsOf: "ACORD-ARCHIVE".utf8)
        d.append(0x00)
        d.append(0x0A) // \n
        return d
    }()

    /// splits raw file bytes on the binary sentinel into (text, optional archive zip).
    static func splitFileBytes(_ data: Data) -> (Data, Data?) {
        let sentinel = binarySentinel
        guard let range = data.range(of: sentinel, options: .backwards) else {
            return (data, nil)
        }
        let text = data.subdata(in: 0..<range.lowerBound)
        let archive = data.subdata(in: range.upperBound..<data.count)
        return (text, archive.isEmpty ? nil : archive)
    }

    /// concatenates text + sentinel + archive, ensuring a newline before the sentinel.
    static func embedArchiveInMd(text: Data, archive: Data) -> Data {
        var out = Data(capacity: text.count + binarySentinel.count + archive.count)
        out.append(text)
        if !text.isEmpty && text.last != 0x0A {
            out.append(0x0A)
        }
        out.append(binarySentinel)
        out.append(archive)
        return out
    }

    /// checks whether url resolves to an .md inside the configured notes library.
    func isAcordNote(_ url: URL) -> Bool {
        AppState.isAcordNote(url, library: ConfigManager.shared.autoSaveDirectory)
    }

    private static func isAcordNote(_ url: URL, library: String) -> Bool {
        let format = FileFormat.from(filename: url.lastPathComponent)
        guard format.isMarkdown else { return false }
        let dir = URL(fileURLWithPath: library)
            .standardizedFileURL.resolvingSymlinksInPath()
        let standardized = url.standardizedFileURL.resolvingSymlinksInPath()
        return standardized.path.hasPrefix(dir.path + "/")
            || standardized.path == dir.path
    }

    /// computes the <notes_dir>/.external/ autosave shadow path of an external file.
    func externalAutosaveShadowURL(for original: URL) -> URL {
        let trimmed = original.standardizedFileURL.path
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let encoded = trimmed.map { ch -> Character in
            (ch == "/" || ch == "\\" || ch == ":") ? "." : ch
        }
        let name = String(encoded) + ".md"
        let dir = URL(fileURLWithPath: ConfigManager.shared.autoSaveDirectory)
            .appendingPathComponent(".external", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent(name)
    }

    /// computes the <notes_dir>/.external/ archive companion path of an external file.
    func externalSidecarPath(for original: URL) -> URL {
        let trimmed = original.standardizedFileURL.path
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let encoded = trimmed.map { ch -> Character in
            (ch == "/" || ch == "\\" || ch == ":") ? "." : ch
        }
        let name = String(encoded) + ".acord"
        return URL(fileURLWithPath: ConfigManager.shared.autoSaveDirectory)
            .appendingPathComponent(".external", isDirectory: true)
            .appendingPathComponent(name)
    }

    /// reads the companion archive zip of an external file, returning nil when absent.
    func readExternalSidecar(for original: URL) -> Data? {
        try? Data(contentsOf: externalSidecarPath(for: original))
    }

    /// writes or clears the companion archive of an external file.
    func writeExternalSidecar(for original: URL, archive: Data?) {
        let path = externalSidecarPath(for: original)
        if let archive = archive, !archive.isEmpty {
            let parent = path.deletingLastPathComponent()
            try? FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
            try? archive.write(to: path, options: .atomic)
        } else {
            try? FileManager.default.removeItem(at: path)
        }
    }

    /// strips the sidecar archive comment from text, leaving only the markdown body.
    private static func stripArchiveForExternalSave(_ text: String) -> String {
        var body = stripSidecarArchive(text)
        // trim trailing blank lines left behind by the stripped comment.
        while body.hasSuffix("\n\n") {
            body.removeLast()
        }
        return body
    }

    // MARK: - Note operations

    func newNote() {
        guard saveCurrentIfNeeded() else { return }
        cleanupBlankNote(currentNoteID)
        let id = bridge.newDocument()
        currentNoteID = id
        selectedNoteIDs = [id]
        NotificationCenter.default.post(name: .newNoteSeeded, object: nil)
        documentText = "# "
        evalResults = [:]
        modified = false
        currentFileURL = nil
        currentFileFormat = .markdown
        baseline = nil
        refreshNoteList()
        onLoadedTextChanged?(documentText)
    }

    func selectNote(_ id: UUID, extend: Bool = false, range: Bool = false) {
        if range, let anchor = selectedNoteIDs.first {
            guard let anchorIdx = noteList.firstIndex(where: { $0.id == anchor }),
                  let targetIdx = noteList.firstIndex(where: { $0.id == id }) else {
                selectedNoteIDs = [id]
                return
            }
            let lo = min(anchorIdx, targetIdx)
            let hi = max(anchorIdx, targetIdx)
            selectedNoteIDs = Set(noteList[lo...hi].map(\.id))
        } else if extend {
            if selectedNoteIDs.contains(id) {
                selectedNoteIDs.remove(id)
            } else {
                selectedNoteIDs.insert(id)
            }
        } else {
            selectedNoteIDs = [id]
        }
    }

    func openNote(_ id: UUID) {
        guard saveCurrentIfNeeded() else { return }
        cleanupBlankNote(currentNoteID)
        if bridge.cacheLoad(id) {
            currentNoteID = id
            selectedNoteIDs = [id]
            documentText = bridge.getText(id)
            modified = false
            evaluate()
            onLoadedTextChanged?(documentText)
        }
    }

    func loadNote(_ id: UUID) {
        openNote(id)
    }

    @discardableResult
    func saveNote() -> Bool {
        bridge.setText(currentNoteID, text: documentText)
        if let url = currentFileURL {
            if let conflict = conflict(openText: documentText) {
                onConflict?(conflict)
                return false
            }
            if let refusal = writeCurrent(to: url) {
                onRefused?(refusal)
                return false
            }
            cleanText = documentText
        }
        let _ = bridge.cacheSave(currentNoteID)
        modified = false
        refreshNoteList()
        return true
    }

    private func writeCurrent(to url: URL) -> String? {
        writeNoteFile(text: textForExternalSave(format: currentFileFormat), to: url)
    }

    private func diskCopy(of url: URL) -> DiskCopy? {
        AppState.readDisk(url, inLibrary: isAcordNote(url))
    }

    private static func readDisk(_ url: URL, inLibrary: Bool) -> DiskCopy? {
        guard let bytes = try? Data(contentsOf: url),
              let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              let modified = attrs[.modificationDate] as? Date else { return nil }
        let textBytes = inLibrary ? AppState.splitFileBytes(bytes).0 : bytes
        let text = String(data: textBytes, encoding: .utf8) ?? ""
        let format = FileFormat.from(filename: url.lastPathComponent)
        return DiskCopy(modified: modified, text: format.isCSV ? AppState.csvToMarkdownTable(text) : text)
    }

    private func comparable(_ text: String) -> String {
        if currentFileFormat.isMarkdown || currentFileFormat.isCSV { return text }
        return AppState.stripArchiveForExternalSave(text)
    }

    func conflict(openText: String) -> Conflict? {
        guard let url = currentFileURL, let base = baseline, let disk = diskCopy(of: url) else { return nil }
        return AppState.conflict(base: base, disk: disk, open: comparable(openText))
    }

    private static func conflict(base: DiskCopy, disk: DiskCopy, open: String) -> Conflict? {
        let needs = base.text.withCString { b in
            disk.text.withCString { d in
                open.withCString { o in
                    acord_needs_merge(base.modified.timeIntervalSince1970, b, disk.modified.timeIntervalSince1970, d, o)
                }
            }
        }
        return needs ? Conflict(base: base.text, acord: open, disk: disk.text) : nil
    }

    func checkDisk(openText: String, found: @escaping (Conflict) -> Void) {
        guard !checkingDisk, let url = currentFileURL, let base = baseline else { return }
        checkingDisk = true
        let library = ConfigManager.shared.autoSaveDirectory
        let open = comparable(openText)
        diskQueue.async { [weak self] in
            let disk = AppState.readDisk(url, inLibrary: AppState.isAcordNote(url, library: library))
            let conflict = disk.flatMap { AppState.conflict(base: base, disk: $0, open: open) }
            DispatchQueue.main.async {
                guard let self else { return }
                self.checkingDisk = false
                guard let conflict, self.currentFileURL == url, self.baseline == base else { return }
                found(conflict)
            }
        }
    }

    var hasUnsavedFile: Bool {
        guard let url = currentFileURL, !isAcordNote(url) else { return false }
        return documentText != cleanText
    }

    var fileName: String {
        currentFileURL?.lastPathComponent ?? "Untitled"
    }

    func markClean(_ text: String) {
        cleanText = text
    }

    func saveOnClose() -> Bool {
        if let url = currentFileURL, !isAcordNote(url), !hasUnsavedFile { return true }
        return saveNote()
    }

    func acknowledgeDisk() {
        guard let url = currentFileURL else { return }
        baseline = diskCopy(of: url)
    }

    func keepAcordCopy() -> String? {
        guard let url = currentFileURL else { return nil }
        if let refusal = writeCurrent(to: url) { return refusal }
        cleanText = documentText
        let _ = bridge.cacheSave(currentNoteID)
        modified = false
        refreshNoteList()
        return nil
    }

    func keepDiskCopy() {
        acknowledgeDisk()
        cleanText = documentText
        let _ = bridge.cacheSave(currentNoteID)
        modified = false
    }

    func keepBothCopies() -> String? {
        guard let url = currentFileURL else { return nil }
        let acordURL = AppState.sibling(of: url, keepsAcord: true)
        let diskURL = AppState.sibling(of: url, keepsAcord: false)
        for taken in [acordURL, diskURL] where FileManager.default.fileExists(atPath: taken.path) {
            return "\(taken.lastPathComponent) already exists"
        }
        do {
            try FileManager.default.moveItem(at: url, to: diskURL)
        } catch {
            return error.localizedDescription
        }
        currentFileURL = acordURL
        if currentFileFormat.isMarkdown {
            autoSavePaths[currentNoteID] = isAcordNote(acordURL) ? acordURL : externalAutosaveShadowURL(for: acordURL)
        }
        return keepAcordCopy()
    }

    private static func sibling(of url: URL, keepsAcord: Bool) -> URL {
        guard let cstr = url.path.withCString({ acord_conflict_sibling($0, keepsAcord) }) else { return url }
        let path = String(cString: cstr)
        acord_free_string(cstr)
        return URL(fileURLWithPath: path)
    }

    func saveNoteToFile(_ url: URL) {
        let format = FileFormat.from(filename: url.lastPathComponent)
        let textToSave = textForExternalSave(format: format)
        if let refusal = writeNoteFile(text: textToSave, to: url) {
            onRefused?(refusal)
            return
        }
        cleanText = documentText
        _ = bridge.recordSave(currentNoteID, text: textToSave)
        currentFileURL = url
        currentFileFormat = format
        baseline = diskCopy(of: url)
        // pins the autosave target, routing external destinations to a local shadow.
        if format.isMarkdown {
            autoSavePaths[currentNoteID] = isAcordNote(url)
                ? url
                : externalAutosaveShadowURL(for: url)
        }
        modified = false
    }

    /// writes note content to url, embedding the archive inline or stashing it externally.
    private func writeNoteFile(text: String, to url: URL) -> String? {
        let archive = takeArchiveBytesFromViewport?()
        let inLibrary = isAcordNote(url)
        let textData = Data(text.utf8)
        let payload: Data
        if inLibrary, let archive = archive {
            payload = AppState.embedArchiveInMd(text: textData, archive: archive)
        } else {
            payload = textData
        }
        if let refusal = bridge.writeDocument(payload, to: url) { return refusal }
        if !inLibrary {
            writeExternalSidecar(for: url, archive: archive)
        }
        if url == currentFileURL {
            baseline = diskCopy(of: url)
        }
        return nil
    }

    /// projects documentText into the target format, converting CSV or stripping the archive comment.
    private func textForExternalSave(format: FileFormat) -> String {
        if format.isCSV { return markdownTableToCSV(documentText) }
        if format.isMarkdown { return documentText }
        return AppState.stripArchiveForExternalSave(documentText)
    }

    func loadNoteFromFile(_ url: URL) {
        let format = FileFormat.from(filename: url.lastPathComponent)
        guard let bytes = try? Data(contentsOf: url) else { return }

        let inLibrary = isAcordNote(url)
        let (textBytes, embeddedArchive): (Data, Data?) = inLibrary
            ? AppState.splitFileBytes(bytes)
            : (bytes, nil)
        let archive = embeddedArchive ?? (inLibrary ? nil : readExternalSidecar(for: url))
        let text = String(data: textBytes, encoding: .utf8) ?? ""

        guard let id = bridge.installDocument(text: text) else { return }

        // routes external files to a local shadow under .external/.
        if format.isMarkdown {
            autoSavePaths[id] = inLibrary ? url : externalAutosaveShadowURL(for: url)
        }
        currentNoteID = id
        currentFileURL = url
        currentFileFormat = format
        baseline = diskCopy(of: url)
        if format.isCSV {
            documentText = AppState.csvToMarkdownTable(text)
        } else {
            documentText = text
        }
        modified = false
        let _ = bridge.cacheSave(id)
        evaluate()
        refreshNoteList()
        onLoadedTextChanged?(documentText)
        if let archive = archive {
            applyArchiveBytesToViewport?(archive)
        }
    }

    // MARK: - CSV conversion

    private static func csvToMarkdownTable(_ csv: String) -> String {
        let rows = parseCSVRows(csv)
        guard let header = rows.first, !header.isEmpty else { return csv }

        var lines: [String] = []
        lines.append("| " + header.joined(separator: " | ") + " |")
        lines.append("| " + header.map { _ in "---" }.joined(separator: " | ") + " |")
        for row in rows.dropFirst() {
            var cells = row
            while cells.count < header.count { cells.append("") }
            lines.append("| " + cells.prefix(header.count).joined(separator: " | ") + " |")
        }
        return lines.joined(separator: "\n")
    }

    private func markdownTableToCSV(_ markdown: String) -> String {
        let lines = markdown.components(separatedBy: "\n").filter { !$0.isEmpty }
        var csvRows: [String] = []

        for line in lines {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard trimmed.hasPrefix("|") else { continue }
            if isTableSeparatorLine(trimmed) { continue }
            let cells = extractTableCells(trimmed)
            csvRows.append(cells.map { escapeCSVField($0) }.joined(separator: ","))
        }

        return csvRows.joined(separator: "\n") + "\n"
    }

    private static func parseCSVRows(_ csv: String) -> [[String]] {
        var rows: [[String]] = []
        var current: [String] = []
        var field = ""
        var inQuotes = false
        let chars = Array(csv)
        var i = 0

        while i < chars.count {
            let ch = chars[i]
            if inQuotes {
                if ch == "\"" {
                    if i + 1 < chars.count && chars[i + 1] == "\"" {
                        field.append("\"")
                        i += 2
                        continue
                    }
                    inQuotes = false
                } else {
                    field.append(ch)
                }
            } else {
                if ch == "\"" {
                    inQuotes = true
                } else if ch == "," {
                    current.append(field.trimmingCharacters(in: .whitespaces))
                    field = ""
                } else if ch == "\n" || ch == "\r" {
                    current.append(field.trimmingCharacters(in: .whitespaces))
                    field = ""
                    if !current.isEmpty {
                        rows.append(current)
                    }
                    current = []
                    if ch == "\r" && i + 1 < chars.count && chars[i + 1] == "\n" {
                        i += 1
                    }
                } else {
                    field.append(ch)
                }
            }
            i += 1
        }

        if !field.isEmpty || !current.isEmpty {
            current.append(field.trimmingCharacters(in: .whitespaces))
            rows.append(current)
        }

        return rows
    }

    private func isTableSeparatorLine(_ line: String) -> Bool {
        let stripped = line.replacingOccurrences(of: " ", with: "")
        return stripped.allSatisfy { "|:-".contains($0) } && stripped.contains("-")
    }

    private func extractTableCells(_ line: String) -> [String] {
        var trimmed = line.trimmingCharacters(in: .whitespaces)
        if trimmed.hasPrefix("|") { trimmed = String(trimmed.dropFirst()) }
        if trimmed.hasSuffix("|") { trimmed = String(trimmed.dropLast()) }
        return trimmed.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    private func escapeCSVField(_ field: String) -> String {
        if field.contains(",") || field.contains("\"") || field.contains("\n") {
            return "\"" + field.replacingOccurrences(of: "\"", with: "\"\"") + "\""
        }
        return field
    }

    func deleteNote(_ id: UUID) {
        bridge.deleteNote(id)
        if let url = autoSavePaths.removeValue(forKey: id) {
            try? FileManager.default.removeItem(at: url)
        }
        bridge.forgetDocument(id)
        if id == currentNoteID {
            newNote()
        }
        refreshNoteList()
    }

    func deleteNotes(_ ids: Set<UUID>) {
        for id in ids {
            bridge.deleteNote(id)
            if let url = autoSavePaths.removeValue(forKey: id) {
                try? FileManager.default.removeItem(at: url)
            }
        }
        if ids.contains(currentNoteID) {
            let remaining = noteList.first { !ids.contains($0.id) }
            if let next = remaining {
                currentNoteID = next.id
                if bridge.cacheLoad(next.id) {
                    documentText = bridge.getText(next.id)
                }
            } else {
                let id = bridge.newDocument()
                currentNoteID = id
                documentText = ""
            }
            evalResults = [:]
            modified = false
        }
        refreshNoteList()
    }

    func evaluate() {
        evalResults = bridge.evaluate(currentNoteID)
    }

    /// writes a caller-provided text snapshot to disk, bypassing the documentText pipeline.
    func writeAutosavedCopy(text: String) {
        let noteID = currentNoteID
        let bridge = self.bridge
        autoSaveQueue.async {
            _ = bridge.recordAutosave(noteID, text: text)
        }
    }

    func refreshNoteList() {
        var notes = bridge.listNotes()
        notes.removeAll { note in
            let trimmed = note.title.trimmingCharacters(in: .whitespacesAndNewlines)
            let isBlank = trimmed.isEmpty || trimmed == "Untitled"
            return isBlank && note.id != currentNoteID
        }
        noteList = notes
    }

    private func saveCurrentIfNeeded() -> Bool {
        guard modified else { return true }
        return saveNote()
    }

    private func cleanupBlankNote(_ id: UUID) {
        let text = bridge.getText(id)
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            bridge.deleteNote(id)
            if let url = autoSavePaths.removeValue(forKey: id) {
                try? FileManager.default.removeItem(at: url)
            }
        }
    }
}

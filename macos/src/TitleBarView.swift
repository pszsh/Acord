import Cocoa

class TitleBarAccessoryController: NSTitlebarAccessoryViewController {
    let titleView = TitleBarView()

    override func loadView() {
        let container = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 28))
        titleView.translatesAutoresizingMaskIntoConstraints = false
        container.addSubview(titleView)
        NSLayoutConstraint.activate([
            titleView.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            titleView.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            titleView.topAnchor.constraint(equalTo: container.topAnchor),
            titleView.bottomAnchor.constraint(equalTo: container.bottomAnchor),
        ])
        self.view = container
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        layoutAttribute = .top
        fullScreenMinHeight = 28
    }
}

class TitleBarView: NSView {
    private let label = NSTextField(labelWithString: "")
    private let editor = NSTextField()
    private let heldButton = NSButton(title: "", target: nil, action: nil)
    private let heldMenu = NSPopUpButton(frame: .zero, pullsDown: true)
    private var heldReopeners: [() -> Void] = []
    private(set) var isEditing = false

    func setHeld(_ held: [(name: String, reopen: () -> Void)]) {
        heldReopeners = held.map { $0.reopen }
        heldButton.isHidden = held.count != 1
        heldMenu.isHidden = held.count < 2
        if held.count == 1 {
            heldButton.title = held[0].name
        }
        if held.count > 1 {
            heldMenu.removeAllItems()
            heldMenu.addItem(withTitle: "\(held.count) unsaved")
            for item in held {
                heldMenu.addItem(withTitle: item.name)
            }
        }
    }

    @objc private func reopenOnlyHeld(_ sender: NSButton) {
        heldReopeners.first?()
    }

    @objc private func reopenChosenHeld(_ sender: NSPopUpButton) {
        let index = sender.indexOfSelectedItem - 1
        guard heldReopeners.indices.contains(index) else { return }
        heldReopeners[index]()
    }

    var title: String = "" {
        didSet {
            if !isEditing {
                let dt = displayTitle
                label.stringValue = dt.isEmpty ? "Untitled" : dt
                label.textColor = dt.isEmpty ? Theme.current.overlay0 : Theme.current.text
            }
        }
    }

    var onCommit: ((String) -> Void)?

    private var displayTitle: String {
        let trimmed = title.trimmingCharacters(in: .whitespaces)
        if trimmed.hasPrefix("# ") {
            return String(trimmed.dropFirst(2))
        }
        return trimmed
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        setup()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        setup()
    }

    private func setup() {
        label.font = Theme.titleFont(ofSize: 13)
        label.textColor = Theme.current.overlay0
        label.backgroundColor = .clear
        label.isBezeled = false
        label.isEditable = false
        label.isSelectable = false
        label.alignment = .center
        label.lineBreakMode = .byTruncatingTail
        label.cell?.truncatesLastVisibleLine = true
        label.translatesAutoresizingMaskIntoConstraints = false
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultLow, for: .horizontal)
        label.stringValue = "Untitled"

        editor.font = Theme.titleFont(ofSize: 13)
        editor.textColor = Theme.current.text
        editor.backgroundColor = Theme.current.surface0
        editor.isBezeled = false
        editor.isEditable = true
        editor.isSelectable = true
        editor.alignment = .center
        editor.focusRingType = .none
        editor.cell?.lineBreakMode = .byTruncatingTail
        editor.translatesAutoresizingMaskIntoConstraints = false
        editor.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        editor.setContentHuggingPriority(.defaultLow, for: .horizontal)
        editor.isHidden = true
        editor.delegate = self

        for control in [heldButton, heldMenu] as [NSControl] {
            control.font = Theme.textFont(ofSize: 12)
            control.isHidden = true
            control.translatesAutoresizingMaskIntoConstraints = false
        }
        heldButton.bezelStyle = .inline
        heldButton.target = self
        heldButton.action = #selector(reopenOnlyHeld(_:))
        heldMenu.bezelStyle = .inline
        heldMenu.target = self
        heldMenu.action = #selector(reopenChosenHeld(_:))

        addSubview(label)
        addSubview(editor)
        addSubview(heldButton)
        addSubview(heldMenu)

        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: centerXAnchor),
            label.centerYAnchor.constraint(equalTo: centerYAnchor),
            label.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.5),

            editor.centerXAnchor.constraint(equalTo: centerXAnchor),
            editor.centerYAnchor.constraint(equalTo: centerYAnchor),
            editor.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, multiplier: 0.5),

            heldButton.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            heldButton.centerYAnchor.constraint(equalTo: centerYAnchor),
            heldMenu.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -10),
            heldMenu.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])

        let dblClick = NSClickGestureRecognizer(target: self, action: #selector(handleDoubleClick(_:)))
        dblClick.numberOfClicksRequired = 2
        dblClick.delaysPrimaryMouseButtonEvents = false
        addGestureRecognizer(dblClick)
    }

    @objc private func handleDoubleClick(_ sender: NSClickGestureRecognizer) {
        if !isEditing { beginEditing() }
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 && !isEditing {
            beginEditing()
            return
        }
        super.mouseDown(with: event)
    }

    func beginEditing() {
        isEditing = true
        editor.stringValue = title
        label.isHidden = true
        editor.isHidden = false
        window?.makeFirstResponder(editor)
        editor.currentEditor()?.selectAll(nil)
    }

    func endEditing() {
        guard isEditing else { return }
        isEditing = false
        let raw = editor.stringValue
        onCommit?(raw)
        let dt = displayTitle
        label.stringValue = dt.isEmpty ? "Untitled" : dt
        label.textColor = dt.isEmpty ? Theme.current.overlay0 : Theme.current.text
        editor.isHidden = true
        label.isHidden = false
    }

    func updateColors() {
        let dt = displayTitle
        label.textColor = dt.isEmpty ? Theme.current.overlay0 : Theme.current.text
        editor.textColor = Theme.current.text
        editor.backgroundColor = Theme.current.surface0
    }
}

extension TitleBarView: NSTextFieldDelegate {
    func controlTextDidEndEditing(_ obj: Notification) {
        endEditing()
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.insertNewline(_:)) {
            endEditing()
            NotificationCenter.default.post(name: .focusEditor, object: nil)
            return true
        }
        if sel == #selector(NSResponder.cancelOperation(_:)) {
            endEditing()
            return true
        }
        return false
    }
}

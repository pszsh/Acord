#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub command: bool,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct Binding {
    pub name: &'static str,
    pub chord: Chord,
}

const fn command(key: &'static str) -> Chord {
    Chord { command: true, control: false, alt: false, shift: false, key }
}

const fn command_shift(key: &'static str) -> Chord {
    Chord { command: true, control: false, alt: false, shift: true, key }
}

const fn command_alt(key: &'static str) -> Chord {
    Chord { command: true, control: false, alt: true, shift: false, key }
}

const fn control(key: &'static str) -> Chord {
    Chord { command: false, control: true, alt: false, shift: false, key }
}

const fn bare(key: &'static str) -> Chord {
    Chord { command: false, control: false, alt: false, shift: false, key }
}

const fn bind(name: &'static str, chord: Chord) -> Binding {
    Binding { name, chord }
}

pub const BINDINGS: &[Binding] = &[
    bind("New Window", command("N")),
    bind("New Note", command_shift("N")),
    bind("Open", command("O")),
    bind("Open Folder", command_shift("O")),
    #[cfg(target_os = "macos")]
    bind("Document Browser", control("B")),
    #[cfg(not(target_os = "macos"))]
    bind("Document Browser", Chord { command: false, control: false, alt: true, shift: false, key: "B" }),
    bind("Save", command("S")),
    bind("Save As", command_shift("S")),
    bind("Print", command("P")),
    bind("Settings", command(",")),
    bind("Quit", command("Q")),
    bind("Undo", command("Z")),
    bind("Redo", command_shift("Z")),
    bind("Cut", command("X")),
    bind("Copy", command("C")),
    bind("Paste", command("V")),
    bind("Select All", command("A")),
    bind("Bold", command("B")),
    bind("Italic", command("I")),
    bind("Underline", command("U")),
    bind("Strikethrough", command_shift("X")),
    bind("Blockquote", command_shift(".")),
    bind("Clear Style", command("E")),
    bind("Insert Table", command("T")),
    bind("Evaluate All", command("R")),
    bind("Find", command("F")),
    bind("Find Next", command("G")),
    bind("Find Previous", command_shift("G")),
    bind("Editor Mode", control("I")),
    bind("Live Mode", control("/")),
    bind("View Mode", control("Esc")),
    bind("Editor Mode, from View", bare("i")),
    bind("Search, from View", bare("/")),
    bind("Insert Row Above", command_alt("↑")),
    bind("Insert Row Below", command_alt("↓")),
    bind("Insert Column Left", command_alt("←")),
    bind("Insert Column Right", command_alt("→")),
    bind("Delete Row", command_alt("⌫")),
    bind("Delete Column", Chord { command: true, control: false, alt: true, shift: true, key: "⌫" }),
    bind("Zoom In", command("=")),
    bind("Zoom Out", command("-")),
    #[cfg(target_os = "macos")]
    bind("Actual Size", command("0")),
    #[cfg(not(target_os = "macos"))]
    bind("Actual Size", command_shift("0")),
];

pub fn chord(name: &str) -> Chord {
    BINDINGS
        .iter()
        .find(|binding| binding.name == name)
        .unwrap_or_else(|| panic!("`{name}` is in the key bindings table"))
        .chord
}

impl Chord {
    #[cfg(target_os = "macos")]
    pub fn label(&self) -> String {
        let marks = [(self.control, "⌃"), (self.alt, "⌥"), (self.shift, "⇧"), (self.command, "⌘")];
        let held: String = marks.iter().filter(|(on, _)| *on).map(|(_, mark)| *mark).collect();
        format!("{held}{}", self.key)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn label(&self) -> String {
        let names = [(self.command || self.control, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift")];
        let mut parts: Vec<&str> = names.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect();
        parts.push(self.key);
        parts.join("+")
    }
}

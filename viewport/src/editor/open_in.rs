#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPlace {
    Here,
    Pane,
    Window,
}

impl OpenPlace {
    pub fn name(self) -> &'static str {
        match self {
            OpenPlace::Here => "here",
            OpenPlace::Pane => "pane",
            OpenPlace::Window => "window",
        }
    }

    fn from_name(name: &str) -> Option<OpenPlace> {
        [OpenPlace::Here, OpenPlace::Pane, OpenPlace::Window].into_iter().find(|place| place.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    Tests,
    Lib,
    Menu,
    Recent,
    Sidebar,
    Browser,
    Apps,
}

impl Opened {
    pub const ALL: [Opened; 7] =
        [Opened::Tests, Opened::Lib, Opened::Menu, Opened::Recent, Opened::Sidebar, Opened::Browser, Opened::Apps];

    pub fn key(self) -> &'static str {
        match self {
            Opened::Tests => "saplingTestsOpenIn",
            Opened::Lib => "libOpensIn",
            Opened::Menu => "menuOpensIn",
            Opened::Recent => "recentOpensIn",
            Opened::Sidebar => "sidebarOpensIn",
            Opened::Browser => "browserOpensIn",
            Opened::Apps => "appsOpenIn",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Opened::Tests => "Sapling tests",
            Opened::Lib => "lib.a",
            Opened::Menu => "Files from Open",
            Opened::Recent => "Files from Open Recent",
            Opened::Sidebar => "Files from the sidebar",
            Opened::Browser => "Files from the document browser",
            Opened::Apps => "Files from other apps",
        }
    }

    pub fn choices(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Opened::Tests | Opened::Lib => &[("A pane", "pane"), ("A window", "window")],
            _ => &[("This window", "here"), ("A pane", "pane"), ("A window", "window")],
        }
    }

    pub fn usual(self) -> OpenPlace {
        match self {
            Opened::Tests | Opened::Lib => OpenPlace::Pane,
            Opened::Recent | Opened::Sidebar | Opened::Browser => OpenPlace::Here,
            Opened::Apps if cfg!(target_os = "ios") => OpenPlace::Here,
            Opened::Menu | Opened::Apps => OpenPlace::Window,
        }
    }

    pub fn place(self, saved: &str) -> OpenPlace {
        OpenPlace::from_name(saved)
            .filter(|place| self.choices().iter().any(|(_, name)| *name == place.name()))
            .unwrap_or_else(|| self.usual())
    }
}

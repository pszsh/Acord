use std::cell::{Cell, OnceCell};
use std::path::PathBuf;

use acord_viewport::editor::LayoutMode;
use acord_viewport::keymap::{self, Chord};
use acord_viewport::{EditorState, RenderMode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu, NSMenuItem, NSMenuItemValidation};
use objc2_foundation::{NSObject, NSString};

use super::{main_thread, send};
use crate::{Action, Wake};

const PAIRS: [(&str, u8); 6] = [
    ("Parens ( )", 1),
    ("Brackets [ ]", 2),
    ("Braces { }", 4),
    ("Single quotes ' '", 8),
    ("Double quotes \" \"", 16),
    ("Backticks ` `", 32),
];

const AUTO_PAIR_TAG: isize = 1000;
const RECENT_TAG: isize = 2000;

#[derive(Clone, Copy)]
struct Shown {
    render: RenderMode,
    layout: LayoutMode,
    snapping: bool,
    pairs: u8,
}

thread_local! {
    static TARGET: OnceCell<Retained<Target>> = const { OnceCell::new() };
    static SHOWN: Cell<Option<Shown>> = const { Cell::new(None) };
    static RECENT: OnceCell<Retained<NSMenu>> = const { OnceCell::new() };
}

const ACTIONS: [Action; 28] = [
    Action::NewWindow,
    Action::NewNote,
    Action::Open,
    Action::OpenFolder,
    Action::ClearRecent,
    Action::Save,
    Action::SaveAs,
    Action::Print,
    Action::OpenStorage,
    Action::OpenLib,
    Action::Settings,
    Action::Quit,
    Action::Bold,
    Action::Italic,
    Action::InsertTable,
    Action::ClearStyle,
    Action::SmartEval,
    Action::Live,
    Action::Editor,
    Action::View,
    Action::Free,
    Action::Relative,
    Action::Anchored,
    Action::Snapping,
    Action::ToggleBrowser,
    Action::ZoomIn,
    Action::ZoomOut,
    Action::ZoomReset,
];

fn tag(action: Action) -> isize {
    match action {
        Action::AutoPair(bit) => AUTO_PAIR_TAG + bit as isize,
        Action::OpenRecent(index) => RECENT_TAG + index as isize,
        other => ACTIONS.iter().position(|a| *a == other).expect("every menu action is listed") as isize + 1,
    }
}

fn action(tag: isize) -> Option<Action> {
    match tag {
        RECENT_TAG.. => Some(Action::OpenRecent((tag - RECENT_TAG) as usize)),
        AUTO_PAIR_TAG.. => Some(Action::AutoPair((tag - AUTO_PAIR_TAG) as u8)),
        _ => ACTIONS.get((tag - 1) as usize).copied(),
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AcordMenuTarget"]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSMenuItemValidation for Target {
        #[unsafe(method(validateMenuItem:))]
        fn validate_menu_item(&self, item: &NSMenuItem) -> bool {
            if let (Some(shown), Some(action)) = (SHOWN.get(), action(item.tag())) {
                let on = match action {
                    Action::Live => Some(shown.render == RenderMode::Live),
                    Action::Editor => Some(shown.render == RenderMode::Editor),
                    Action::View => Some(shown.render == RenderMode::View),
                    Action::Free => Some(shown.layout == LayoutMode::Free),
                    Action::Relative => Some(shown.layout == LayoutMode::Relative),
                    Action::Anchored => Some(shown.layout == LayoutMode::Anchored),
                    Action::Snapping => Some(shown.snapping),
                    Action::AutoPair(bit) => Some(shown.pairs & bit != 0),
                    _ => None,
                };
                if let Some(on) = on {
                    item.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
                }
            }
            true
        }
    }

    impl Target {
        #[unsafe(method(act:))]
        fn act(&self, item: &NSMenuItem) {
            if let Some(action) = action(item.tag()) {
                send(Wake::Menu(action));
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Target> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

pub fn reflect(state: &EditorState, pairs: u8) {
    SHOWN.set(Some(Shown { render: state.render_mode, layout: state.default_object_mode, snapping: state.snapping, pairs }));
}

struct Builder {
    mtm: MainThreadMarker,
    target: Retained<Target>,
}

impl Builder {
    fn item(&self, title: &str, action: Sel, key: &str) -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        }
    }

    fn header(&self, title: &str) -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm),
                &NSString::from_str(title),
                None,
                &NSString::from_str(""),
            )
        }
    }

    fn ours(&self, title: &str, action: Action, key: &str) -> Retained<NSMenuItem> {
        let item = self.item(title, sel!(act:), key);
        let target: &AnyObject = &self.target;
        unsafe { item.setTarget(Some(target)) };
        item.setTag(tag(action));
        item
    }

    fn bound(&self, title: &str, action: Action, binding: &str) -> Retained<NSMenuItem> {
        Builder::with_chord(self.ours(title, action, ""), keymap::chord(binding))
    }

    fn system(&self, title: &str, action: Sel, binding: &str) -> Retained<NSMenuItem> {
        Builder::with_chord(self.item(title, action, ""), keymap::chord(binding))
    }

    fn with_chord(item: Retained<NSMenuItem>, chord: Chord) -> Retained<NSMenuItem> {
        let marks = [
            (chord.command, NSEventModifierFlags::Command),
            (chord.control, NSEventModifierFlags::Control),
            (chord.alt, NSEventModifierFlags::Option),
            (chord.shift, NSEventModifierFlags::Shift),
        ];
        let mask = marks.iter().filter(|(on, _)| *on).fold(NSEventModifierFlags::empty(), |mask, (_, flag)| mask | *flag);
        item.setKeyEquivalent(&NSString::from_str(&chord.key.to_lowercase()));
        item.setKeyEquivalentModifierMask(mask);
        item
    }

    fn menu(&self, title: &str, items: Vec<Retained<NSMenuItem>>) -> (Retained<NSMenuItem>, Retained<NSMenu>) {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(self.mtm), &NSString::from_str(title));
        for item in items {
            menu.addItem(&item);
        }
        let holder = NSMenuItem::new(self.mtm);
        holder.setSubmenu(Some(&menu));
        (holder, menu)
    }

    fn separator(&self) -> Retained<NSMenuItem> {
        NSMenuItem::separatorItem(self.mtm)
    }
}

pub fn show_recent(recent: &[PathBuf]) {
    let mtm = main_thread();
    let target = TARGET.with(|cell| cell.get_or_init(|| Target::new(mtm)).clone());
    let b = Builder { mtm, target };
    let Some(menu) = RECENT.with(|cell| cell.get().cloned()) else { return };
    menu.removeAllItems();
    for (index, path) in recent.iter().enumerate() {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
        let item = b.ours(&name, Action::OpenRecent(index), "");
        item.setToolTip(Some(&NSString::from_str(&path.display().to_string())));
        menu.addItem(&item);
    }
    if !recent.is_empty() {
        menu.addItem(&b.separator());
    }
    menu.addItem(&b.ours("Clear Menu", Action::ClearRecent, ""));
}

pub fn install(pairs: u8, recent: &[PathBuf]) {
    let mtm = main_thread();
    let target = TARGET.with(|cell| cell.get_or_init(|| Target::new(mtm)).clone());
    let b = Builder { mtm, target };
    let (open_recent, recent_menu) = b.menu("Open Recent", Vec::new());
    open_recent.setTitle(&NSString::from_str("Open Recent"));
    RECENT.with(|cell| cell.set(recent_menu).expect("the menu bar is installed once"));

    let (app, _) = b.menu("Acord", vec![
        b.item("About Acord", sel!(orderFrontStandardAboutPanel:), ""),
        b.separator(),
        b.bound("Settings...", Action::Settings, "Settings"),
        b.separator(),
        b.bound("Quit Acord", Action::Quit, "Quit"),
    ]);

    let (file, _) = b.menu("File", vec![
        b.bound("New Window", Action::NewWindow, "New Window"),
        b.bound("New Note", Action::NewNote, "New Note"),
        b.bound("Open...", Action::Open, "Open"),
        b.bound("Open Folder...", Action::OpenFolder, "Open Folder"),
        open_recent,
        b.ours("Open lib.a", Action::OpenLib, ""),
        b.separator(),
        b.bound("Save", Action::Save, "Save"),
        b.bound("Save As...", Action::SaveAs, "Save As"),
        b.separator(),
        b.bound("Print...", Action::Print, "Print"),
        b.separator(),
        b.ours("Open Storage Directory", Action::OpenStorage, ""),
    ]);

    let auto_pair: Vec<Retained<NSMenuItem>> = PAIRS
        .iter()
        .map(|(label, bit)| {
            let item = b.ours(label, Action::AutoPair(*bit), "");
            item.setState(if pairs & bit != 0 { NSControlStateValueOn } else { NSControlStateValueOff });
            item
        })
        .collect();
    let (auto_pair, _) = b.menu("Auto Pair", auto_pair);
    auto_pair.setTitle(&NSString::from_str("Auto Pair"));
    let find = b.system("Find...", sel!(performFindPanelAction:), "Find");
    find.setTag(1);
    let (edit, _) = b.menu("Edit", vec![
        b.system("Undo", sel!(undo:), "Undo"),
        b.system("Redo", sel!(redo:), "Redo"),
        b.separator(),
        b.system("Cut", sel!(cut:), "Cut"),
        b.system("Copy", sel!(copy:), "Copy"),
        b.system("Paste", sel!(paste:), "Paste"),
        b.system("Select All", sel!(selectAll:), "Select All"),
        b.separator(),
        b.bound("Bold", Action::Bold, "Bold"),
        b.bound("Italic", Action::Italic, "Italic"),
        b.bound("Clear Style", Action::ClearStyle, "Clear Style"),
        b.separator(),
        b.bound("Insert Table", Action::InsertTable, "Insert Table"),
        b.ours("Smart Eval", Action::SmartEval, ""),
        b.separator(),
        find,
        b.separator(),
        auto_pair,
    ]);

    let (render, _) = b.menu("Render", vec![
        b.header("Modes"),
        b.ours("Live", Action::Live, ""),
        b.ours("Editor", Action::Editor, ""),
        b.ours("View", Action::View, ""),
    ]);

    let (mode, _) = b.menu("Mode", vec![
        b.ours("Free", Action::Free, ""),
        b.ours("Relative", Action::Relative, ""),
        b.ours("Anchored", Action::Anchored, ""),
        b.separator(),
        b.ours("Snapping", Action::Snapping, ""),
    ]);

    let (view, _) = b.menu("View", vec![
        b.bound("Document Browser", Action::ToggleBrowser, "Document Browser"),
        b.separator(),
        b.bound("Zoom In", Action::ZoomIn, "Zoom In"),
        b.bound("Zoom Out", Action::ZoomOut, "Zoom Out"),
        b.bound("Actual Size", Action::ZoomReset, "Actual Size"),
    ]);

    let (window, window_menu) = b.menu("Window", vec![
        b.item("Minimize", sel!(miniaturize:), "m"),
        b.item("Zoom", sel!(zoom:), ""),
    ]);

    let (_, main) = b.menu("", vec![app, file, edit, render, mode, view, window]);
    let app = NSApplication::sharedApplication(mtm);
    app.setMainMenu(Some(&main));
    app.setWindowsMenu(Some(&window_menu));
    show_recent(recent);
}

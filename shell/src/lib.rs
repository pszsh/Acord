mod app;
mod config;
mod disk;
mod editor;
mod files;
mod prompt;

#[cfg(not(target_os = "ios"))]
mod dialog;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod keys;
#[cfg(target_os = "macos")]
mod macos;

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewWindow,
    NewNote,
    Open,
    Save,
    SaveAs,
    Print,
    OpenStorage,
    Settings,
    Quit,
    Bold,
    Italic,
    InsertTable,
    ClearStyle,
    SmartEval,
    Live,
    Editor,
    View,
    Free,
    Relative,
    Anchored,
    Snapping,
    AutoPair(u8),
    ToggleBrowser,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

#[derive(Debug)]
pub enum Wake {
    Menu(Action),
    Opened(Vec<PathBuf>),
    Reopen(usize),
    Answer(winit::window::WindowId, usize),
    Dialog,
    Disk(disk::Checked),
}

pub fn run() {
    let event_loop = app::event_loop();
    let mut app = app::App::new(event_loop.create_proxy());
    event_loop.run_app(&mut app).expect("the event loop runs until Acord quits");
}

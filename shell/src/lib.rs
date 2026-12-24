mod app;
mod config;
mod disk;
mod docked;
mod editor;
mod files;
mod prompt;
mod recent;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod setup;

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
    OpenFolder,
    OpenRecent(usize),
    ClearRecent,
    Save,
    SaveAs,
    Print,
    OpenStorage,
    OpenLib,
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
    OpenSaved(usize),
    Git(winit::window::WindowId, Result<std::collections::BTreeMap<PathBuf, acord_viewport::workspace::GitMark>, String>),
    Answer(winit::window::WindowId, usize),
    Dialog,
    Disk(disk::Checked),
    Output,
    Compiled(winit::window::WindowId),
    #[cfg(target_os = "macos")]
    Associated(winit::window::WindowId, Result<usize, String>),
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn setup_if_asked() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--setup") {
        return;
    }
    let done = setup::chosen(&args[1..]).and_then(setup::carried_out);
    if let Err(why) = &done {
        eprintln!("{why}");
    }
    std::process::exit(if done.is_ok() { 0 } else { 1 });
}

pub fn run() {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    setup_if_asked();
    let event_loop = app::event_loop();
    let mut app = app::App::new(event_loop.create_proxy());
    event_loop.run_app(&mut app).expect("the event loop runs until Acord quits");
}

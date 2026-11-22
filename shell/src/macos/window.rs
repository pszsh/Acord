use std::path::Path;

use objc2::rc::Retained;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication, NSColor, NSScreen, NSView, NSWindow, NSWorkspace};
use objc2_foundation::{NSSize, NSString, NSURL};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use super::main_thread;

pub fn ns_window(window: &Window) -> Retained<NSWindow> {
    let handle = window.window_handle().expect("a live window has a handle");
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { unreachable!("a macOS window has an AppKit handle") };
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    view.window().expect("winit's view sits in its window")
}

pub fn configure(window: &Window, autosave: Option<&str>) {
    super::keys::install();
    super::wheel::install();
    let ns = ns_window(window);
    paint(&ns);
    if let Some(name) = autosave {
        ns.setFrameAutosaveName(&NSString::from_str(name));
        fit_to_screen(&ns);
    }
    ns.center();
}

pub fn configure_browser(window: &Window) {
    let ns = ns_window(window);
    paint(&ns);
    ns.setFrameAutosaveName(&NSString::from_str("AcordBrowser"));
    fit_to_screen(&ns);
    ns.center();
}

fn fit_to_screen(ns: &NSWindow) {
    let screen = NSScreen::mainScreen(main_thread()).expect("a window opens while a screen is attached");
    let mut frame = ns.frame();
    frame.size = fitted(frame.size, screen.visibleFrame().size);
    ns.setFrame_display(frame, false);
}

fn fitted(window: NSSize, screen: NSSize) -> NSSize {
    NSSize::new(window.width.min(screen.width), window.height.min(screen.height))
}

pub fn background(window: &Window) {
    paint(&ns_window(window));
}

fn paint(ns: &NSWindow) {
    let base = acord_viewport::current_palette().base;
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(base.r as f64, base.g as f64, base.b as f64, 1.0);
    ns.setBackgroundColor(Some(&color));
}

pub fn listed(window: &Window, listed: bool) {
    ns_window(window).setExcludedFromWindowsMenu(!listed);
}

pub fn appearance(mode: &str) {
    let named = match mode {
        "dark" => Some(unsafe { NSAppearanceNameDarkAqua }),
        "light" => Some(unsafe { NSAppearanceNameAqua }),
        _ => None,
    };
    let appearance = named.and_then(NSAppearance::appearanceNamed);
    NSApplication::sharedApplication(main_thread()).setAppearance(appearance.as_deref());
}

pub fn open(path: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace().openURL(&url);
}

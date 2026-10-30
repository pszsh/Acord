use std::cell::RefCell;
use std::sync::Once;

use objc2::runtime::{AnyClass, Bool, Sel};
use objc2::{msg_send, sel, ClassType};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSView, NSWindow};
use winit::window::Window;

const EDITOR_KEYS: [&str; 17] = ["a", "b", "c", "e", "f", "g", "i", "r", "v", "x", "z", "p", "t", "=", "+", "-", "0"];
const EDITOR_SHIFTED_KEYS: [&str; 2] = ["g", "z"];
const BROWSER_KEYS: [&str; 4] = ["a", "c", "v", "x"];

#[cfg(target_arch = "aarch64")]
const RETURNS_BOOL: &std::ffi::CStr = c"B@:@";
#[cfg(not(target_arch = "aarch64"))]
const RETURNS_BOOL: &std::ffi::CStr = c"c@:@";

thread_local! {
    static BROWSERS: RefCell<Vec<*const NSWindow>> = const { RefCell::new(Vec::new()) };
}

pub fn install() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let class = AnyClass::get(c"WinitView").expect("winit registers its view class with its first window");
        let caught: extern "C-unwind" fn(&NSView, Sel, &NSEvent) -> Bool = perform_key_equivalent;
        let imp = super::as_imp(caught as *const ());
        super::add_method(class, sel!(performKeyEquivalent:), imp, RETURNS_BOOL);
    });
}

pub fn browser_window(window: &Window) {
    let ns = super::window::ns_window(window);
    BROWSERS.with(|browsers| browsers.borrow_mut().push(&*ns as *const NSWindow));
}

pub(super) fn in_browser(view: &NSView) -> bool {
    let Some(window) = view.window() else { return false };
    BROWSERS.with(|browsers| browsers.borrow().contains(&(&*window as *const NSWindow)))
}

fn caught(view: &NSView, event: &NSEvent) -> bool {
    let flags = event.modifierFlags().intersection(NSEventModifierFlags::DeviceIndependentFlagsMask);
    let typed = event.charactersIgnoringModifiers().map(|s| s.to_string()).unwrap_or_default();
    let command = flags.contains(NSEventModifierFlags::Command);
    let shift = flags.contains(NSEventModifierFlags::Shift);
    match in_browser(view) {
        true => flags == NSEventModifierFlags::Command && BROWSER_KEYS.contains(&typed.to_lowercase().as_str()),
        false => {
            (command && !shift && EDITOR_KEYS.contains(&typed.as_str()))
                || (command && shift && EDITOR_SHIFTED_KEYS.contains(&typed.as_str()))
        }
    }
}

extern "C-unwind" fn perform_key_equivalent(view: &NSView, _cmd: Sel, event: &NSEvent) -> Bool {
    if caught(view, event) {
        let _: () = unsafe { msg_send![view, keyDown: event] };
        return Bool::YES;
    }
    unsafe { msg_send![super(view, NSView::class()), performKeyEquivalent: event] }
}

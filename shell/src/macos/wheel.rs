use std::sync::OnceLock;

use objc2::runtime::{AnyClass, Imp, Sel};
use objc2::sel;
use objc2_app_kit::{NSEvent, NSEventPhase, NSView};

type ScrollWheel = extern "C-unwind" fn(&NSView, Sel, &NSEvent);

static WINIT_SCROLL_WHEEL: OnceLock<Imp> = OnceLock::new();

pub fn install() {
    WINIT_SCROLL_WHEEL.get_or_init(|| {
        let class = AnyClass::get(c"WinitView").expect("winit registers its view class with its first window");
        let method = class.instance_method(sel!(scrollWheel:)).expect("winit's view answers scrollWheel:");
        let ours: ScrollWheel = scroll_wheel;
        unsafe { method.set_implementation(super::as_imp(ours as *const ())) }
    });
}

extern "C-unwind" fn scroll_wheel(view: &NSView, cmd: Sel, event: &NSEvent) {
    if event.momentumPhase() != NSEventPhase::None && !super::keys::in_browser(view) {
        return;
    }
    let winit = *WINIT_SCROLL_WHEEL.get().expect("the wheel is wrapped before AppKit can call the wrapper");
    let winit: ScrollWheel = unsafe { std::mem::transmute::<Imp, ScrollWheel>(winit) };
    winit(view, cmd, event);
}

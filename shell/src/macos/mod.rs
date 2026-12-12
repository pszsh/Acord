pub mod alert;
pub mod associations;
pub mod fonts;
pub mod keys;
pub mod menu;
pub mod title;
pub mod wheel;
pub mod window;

use std::cell::{OnceCell, RefCell};
use std::ffi::CStr;
use std::path::PathBuf;

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use objc2_foundation::{NSArray, NSURL};
use winit::event_loop::EventLoopProxy;

use crate::config::Config;
use crate::{Action, Wake};

thread_local! {
    static PROXY: OnceCell<EventLoopProxy<Wake>> = const { OnceCell::new() };
    static LAUNCHING_WITH: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(Some(Vec::new())) };
}

pub fn send(wake: Wake) {
    PROXY.with(|proxy| {
        if let Some(proxy) = proxy.get() {
            let _ = proxy.send_event(wake);
        }
    });
}

pub fn proxy() -> EventLoopProxy<Wake> {
    PROXY.with(|proxy| proxy.get().cloned()).expect("the event loop's proxy is installed before anything is sent")
}

pub fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("AppKit is driven from the main thread")
}

pub fn install(proxy: EventLoopProxy<Wake>) {
    PROXY.with(|cell| {
        let _ = cell.set(proxy);
    });
    let app = NSApplication::sharedApplication(main_thread());
    let delegate = app.delegate().expect("winit sets the application's delegate when it makes the event loop");
    let delegate: &AnyObject = (*delegate).as_ref();
    let class = delegate.class();
    let open_urls: extern "C-unwind" fn(&AnyObject, Sel, &NSApplication, &NSArray<NSURL>) = open_urls;
    let should_terminate: extern "C-unwind" fn(&AnyObject, Sel, &NSApplication) -> NSApplicationTerminateReply = should_terminate;
    add_method(class, sel!(application:openURLs:), as_imp(open_urls as *const ()), c"v@:@@");
    add_method(class, sel!(applicationShouldTerminate:), as_imp(should_terminate as *const ()), c"Q@:@");
}

pub fn launched(config: &Config) {
    menu::install(config.auto_pair_flags(), &config.recent());
    window::appearance(config.theme_mode());
}

fn as_imp(function: *const ()) -> Imp {
    unsafe { std::mem::transmute::<*const (), Imp>(function) }
}

pub(crate) fn add_method(class: &AnyClass, selector: Sel, imp: Imp, types: &CStr) {
    let class = class as *const AnyClass as *mut AnyClass;
    let added = unsafe { objc2::ffi::class_addMethod(class, selector, imp, types.as_ptr()) };
    assert!(added.as_bool(), "{selector} is added once, to a class that does not define it");
}

extern "C-unwind" fn open_urls(_this: &AnyObject, _cmd: Sel, _app: &NSApplication, urls: &NSArray<NSURL>) {
    let paths: Vec<PathBuf> = urls.iter().filter_map(|url| url.path()).map(|path| PathBuf::from(path.to_string())).collect();
    let paths = LAUNCHING_WITH.with(|launching| match launching.borrow_mut().as_mut() {
        Some(held) => {
            held.extend(paths);
            None
        }
        None => Some(paths),
    });
    if let Some(paths) = paths {
        send(Wake::Opened(paths));
    }
}

pub fn launch_files() -> Vec<PathBuf> {
    LAUNCHING_WITH.with(|launching| launching.borrow_mut().take()).expect("the files Acord launched with are taken once, as it starts")
}

extern "C-unwind" fn should_terminate(_this: &AnyObject, _cmd: Sel, _app: &NSApplication) -> NSApplicationTerminateReply {
    send(Wake::Menu(Action::Quit));
    NSApplicationTerminateReply::TerminateCancel
}

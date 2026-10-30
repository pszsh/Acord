use std::path::PathBuf;

use acord_viewport::disk::{Conflict, DiskWatch};
use winit::event_loop::EventLoopProxy;
use winit::window::WindowId;

use crate::Wake;

#[derive(Debug)]
pub struct Checked {
    pub window: WindowId,
    pub path: PathBuf,
    pub watch: DiskWatch,
    pub open: String,
    pub conflict: Option<Conflict>,
}

pub struct Check {
    pub window: WindowId,
    pub path: PathBuf,
    pub in_library: bool,
    pub watch: DiskWatch,
    pub open: String,
}

pub fn spawn(check: Check, proxy: EventLoopProxy<Wake>) {
    std::thread::spawn(move || {
        let Check { window, path, in_library, watch, open } = check;
        let conflict = watch.conflict(&path, in_library, &open);
        let _ = proxy.send_event(Wake::Disk(Checked { window, path, watch, open, conflict }));
    });
}

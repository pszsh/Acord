use block2::RcBlock;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSModalResponse};
use objc2_foundation::NSString;
use winit::window::Window;

use super::{main_thread, send};
use crate::prompt::Ask;
use crate::Wake;

pub fn sheet(window: &Window, ask: &Ask) {
    let alert = NSAlert::new(main_thread());
    alert.setMessageText(&NSString::from_str(&ask.message));
    if let Some(detail) = &ask.detail {
        alert.setInformativeText(&NSString::from_str(detail));
    }
    for title in &ask.buttons {
        alert.addButtonWithTitle(&NSString::from_str(title));
    }
    let id = window.id();
    let answered = RcBlock::new(move |response: NSModalResponse| {
        send(Wake::Answer(id, (response - NSAlertFirstButtonReturn) as usize));
    });
    let ns = super::window::ns_window(window);
    ns.makeKeyAndOrderFront(None);
    alert.beginSheetModalForWindow_completionHandler(&ns, Some(&answered));
}

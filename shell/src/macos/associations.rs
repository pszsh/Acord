use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_uniform_type_identifiers::UTType;
use winit::window::WindowId;

use crate::Wake;

struct Tally {
    waiting: usize,
    applied: usize,
    failed: Vec<String>,
}

impl Tally {
    fn settled(&mut self, extension: &str, error: Option<String>) -> Option<Result<usize, String>> {
        self.waiting -= 1;
        match error {
            Some(why) => self.failed.push(format!(".{extension}: {why}")),
            None => self.applied += 1,
        }
        match (self.waiting, self.failed.is_empty()) {
            (0, true) => Some(Ok(self.applied)),
            (0, false) => Some(Err(self.failed.join("\n"))),
            _ => None,
        }
    }
}

pub fn apply(window: WindowId, extensions: Vec<String>) -> Result<(), String> {
    let app = NSBundle::mainBundle().bundleURL();
    let bundled = app.pathExtension().is_some_and(|extension| extension.to_string() == "app");
    if !bundled {
        return Err("Acord is not running from Acord.app, so it cannot be made the default app.".to_string());
    }
    let types: Vec<(String, objc2::rc::Retained<UTType>)> = extensions
        .into_iter()
        .map(|extension| match UTType::typeWithFilenameExtension(&NSString::from_str(&extension)) {
            Some(found) => Ok((extension, found)),
            None => Err(format!(".{extension} has no content type")),
        })
        .collect::<Result<_, _>>()?;
    let proxy = super::proxy();
    let tally = Arc::new(Mutex::new(Tally { waiting: types.len(), applied: 0, failed: Vec::new() }));
    let workspace = NSWorkspace::sharedWorkspace();
    for (extension, content_type) in types {
        let proxy = proxy.clone();
        let tally = tally.clone();
        let done = RcBlock::new(move |error: *mut NSError| {
            let why = unsafe { error.as_ref() }.map(|error| error.localizedDescription().to_string());
            let finished = tally.lock().expect("the tally is never held across a panic").settled(&extension, why);
            if let Some(result) = finished {
                let _ = proxy.send_event(Wake::Associated(window, result));
            }
        });
        workspace.setDefaultApplicationAtURL_toOpenContentType_completionHandler(&app, &content_type, Some(&done));
    }
    Ok(())
}

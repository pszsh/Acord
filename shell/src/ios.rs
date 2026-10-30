use std::cell::RefCell;
use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{UIDocumentPickerDelegate, UIDocumentPickerViewController, UIViewController};
use objc2_uniform_type_identifiers::UTTypeItem;
use winit::event_loop::EventLoopProxy;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::Wake;

thread_local! {
    static LIVE: RefCell<Option<Retained<Picker>>> = const { RefCell::new(None) };
}

pub struct PickerIvars {
    proxy: Option<EventLoopProxy<Wake>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AcordDocumentPicker"]
    #[ivars = PickerIvars]
    pub struct Picker;

    unsafe impl NSObjectProtocol for Picker {}

    unsafe impl UIDocumentPickerDelegate for Picker {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn did_pick(&self, _controller: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            if let Some(proxy) = &self.ivars().proxy {
                let picked: Vec<PathBuf> = urls
                    .iter()
                    .filter_map(|url| url.path())
                    .map(|path| into_documents(Path::new(&path.to_string())))
                    .collect();
                let _ = proxy.send_event(Wake::Opened(picked));
            }
            LIVE.with(|live| live.borrow_mut().take());
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, _controller: &UIDocumentPickerViewController) {
            LIVE.with(|live| live.borrow_mut().take());
        }
    }
);

impl Picker {
    fn new(mtm: MainThreadMarker, proxy: Option<EventLoopProxy<Wake>>) -> Retained<Picker> {
        let this = Self::alloc(mtm).set_ivars(PickerIvars { proxy });
        unsafe { msg_send![super(this), init] }
    }
}

fn documents() -> PathBuf {
    let home = std::env::var_os("HOME").expect("iOS sets HOME to the app container");
    PathBuf::from(home).join("Documents")
}

fn into_documents(from: &Path) -> PathBuf {
    let documents = documents();
    let _ = std::fs::create_dir_all(&documents);
    let to = documents.join(from.file_name().expect("a picked document has a file name"));
    match std::fs::rename(from, &to) {
        Ok(()) => to,
        Err(_) => from.to_path_buf(),
    }
}

fn controller(window: &Window) -> &UIViewController {
    let handle = window.window_handle().expect("a live window has a handle");
    let RawWindowHandle::UiKit(handle) = handle.as_raw() else { unreachable!("an iOS window has a UIKit handle") };
    let controller = handle.ui_view_controller.expect("winit gives every iOS window a view controller");
    unsafe { controller.cast().as_ref() }
}

fn present(window: &Window, picker: Retained<UIDocumentPickerViewController>, proxy: Option<EventLoopProxy<Wake>>) {
    let mtm = MainThreadMarker::new().expect("pickers run on the main thread");
    let delegate = Picker::new(mtm, proxy);
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    LIVE.with(|live| *live.borrow_mut() = Some(delegate));
    controller(window).presentViewController_animated_completion(&picker, true, None);
}

pub fn pick(window: &Window, proxy: EventLoopProxy<Wake>) {
    let mtm = MainThreadMarker::new().expect("pickers run on the main thread");
    let types = NSArray::from_slice(&[unsafe { UTTypeItem }]);
    let picker = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(UIDocumentPickerViewController::alloc(mtm), &types, true);
    present(window, picker, Some(proxy));
}

pub fn export(window: &Window, name: &str, bytes: &[u8]) {
    let mtm = MainThreadMarker::new().expect("pickers run on the main thread");
    let staged = std::env::temp_dir().join(name);
    if std::fs::write(&staged, bytes).is_err() {
        return;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(&staged.to_string_lossy()));
    let urls = NSArray::from_retained_slice(&[url]);
    let picker = UIDocumentPickerViewController::initForExportingURLs_asCopy(UIDocumentPickerViewController::alloc(mtm), &urls, true);
    present(window, picker, None);
}

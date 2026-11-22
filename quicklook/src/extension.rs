use std::ffi::{c_char, c_int, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null_mut, NonNull};

use acord_quicklook::page;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
use objc2::{define_class, AllocAnyThread, ClassType};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSData, NSDictionary, NSError, NSLocalizedDescriptionKey, NSObject, NSString, NSUTF8StringEncoding};
use objc2_quick_look_ui::{QLFilePreviewRequest, QLPreviewProvider, QLPreviewReply, QLPreviewingController};
use objc2_uniform_type_identifiers::UTType;

const ERROR_DOMAIN: &str = "org.else-if.acord.preview";

define_class!(
    #[unsafe(super(QLPreviewProvider, NSObject))]
    #[name = "AcordPreview"]
    struct AcordPreview;

    unsafe impl NSObjectProtocol for AcordPreview {}

    unsafe impl QLPreviewingController for AcordPreview {
        #[unsafe(method(providePreviewForFileRequest:completionHandler:))]
        fn provide_preview(&self, request: &QLFilePreviewRequest, handler: &DynBlock<dyn Fn(*mut QLPreviewReply, *mut NSError)>) {
            match reply(request) {
                Ok(reply) => handler.call((Retained::as_ptr(&reply).cast_mut(), null_mut())),
                Err(why) => handler.call((null_mut(), Retained::as_ptr(&error(&why)).cast_mut())),
            }
        }
    }
);

fn error(why: &str) -> Retained<NSError> {
    let description = NSString::from_str(why);
    let value: &AnyObject = &description;
    let info = NSDictionary::from_slices(&[unsafe { NSLocalizedDescriptionKey }], &[value]);
    unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str(ERROR_DOMAIN), 1, Some(&info)) }
}

fn reply(request: &QLFilePreviewRequest) -> Result<Retained<QLPreviewReply>, String> {
    let url = unsafe { request.fileURL() };
    let path = url.path().ok_or("the file to preview has no path")?.to_string();
    let path = Path::new(&path);
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let extension = path.extension().map(|extension| extension.to_string_lossy().into_owned()).unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|why| format!("{name}: {why}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{name} is not UTF-8 text"))?;
    let html = NSData::with_bytes(page(&name, &text, &extension).as_bytes());
    let html_type = UTType::typeWithIdentifier(&NSString::from_str("public.html")).expect("public.html is a system content type");
    let creation = RcBlock::new(move |_reply: NonNull<QLPreviewReply>, _error: *mut *mut NSError| -> *mut NSData {
        Retained::autorelease_return(html.clone())
    });
    let reply = unsafe {
        QLPreviewReply::initWithDataOfContentType_contentSize_dataCreationBlock(
            QLPreviewReply::alloc(),
            &html_type,
            CGSize::new(800.0, 800.0),
            &creation,
        )
    };
    unsafe {
        reply.setStringEncoding(NSUTF8StringEncoding);
        reply.setTitle(&NSString::from_str(&name));
    }
    Ok(reply)
}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {
    fn NSExtensionMain(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

#[link(name = "QuickLookUI", kind = "framework")]
unsafe extern "C" {
    #[link_name = "OBJC_CLASS_$_QLPreviewProvider"]
    static PREVIEW_PROVIDER: AnyClass;
}

#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {
    #[link_name = "OBJC_CLASS_$_UTType"]
    static CONTENT_TYPE: AnyClass;
}

pub fn run() {
    let provider: &AnyClass = unsafe { &PREVIEW_PROVIDER };
    let content_type: &AnyClass = unsafe { &CONTENT_TYPE };
    assert_eq!(AcordPreview::class().superclass(), Some(provider), "AcordPreview is a QLPreviewProvider from the linked QuickLookUI");
    assert_eq!(UTType::class(), content_type, "UTType comes from the linked UniformTypeIdentifiers");
    let args: Vec<CString> = std::env::args_os()
        .map(|arg| CString::new(arg.as_bytes()).expect("an argument from the system has no interior NUL"))
        .collect();
    let mut argv: Vec<*mut c_char> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    argv.push(null_mut());
    let argc = c_int::try_from(args.len()).expect("the argument count fits a C int");
    std::process::exit(unsafe { NSExtensionMain(argc, argv.as_mut_ptr()) });
}

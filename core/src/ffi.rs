use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::Path;

use crate::document::AcordDoc;
use crate::eval;
use crate::highlight;
use crate::persist;

unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() { return None; }
    unsafe { CStr::from_ptr(ptr).to_str().ok() }
}

fn str_to_cstr(s: &str) -> *mut c_char {
    match CString::new(s) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn acord_doc_new() -> *mut AcordDoc {
    Box::into_raw(Box::new(AcordDoc::new()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_doc_free(doc: *mut AcordDoc) {
    if doc.is_null() { return; }
    unsafe { drop(Box::from_raw(doc)); }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_doc_set_text(doc: *mut AcordDoc, text: *const c_char) {
    let doc = match unsafe { doc.as_mut() } {
        Some(d) => d,
        None => return,
    };
    let text = match unsafe { cstr_to_str(text) } {
        Some(s) => s,
        None => return,
    };
    doc.set_text(text);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_doc_get_text(doc: *const AcordDoc) -> *mut c_char {
    let doc = match unsafe { doc.as_ref() } {
        Some(d) => d,
        None => return std::ptr::null_mut(),
    };
    str_to_cstr(&doc.text)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_doc_evaluate(doc: *mut AcordDoc) -> *mut c_char {
    let doc = match unsafe { doc.as_mut() } {
        Some(d) => d,
        None => return str_to_cstr("[]"),
    };
    let result = doc.evaluate();
    let json = serde_json::to_string(&result).unwrap_or_else(|_| "[]".into());
    str_to_cstr(&json)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_eval_line(text: *const c_char) -> *mut c_char {
    let text = match unsafe { cstr_to_str(text) } {
        Some(s) => s,
        None => return str_to_cstr(""),
    };
    match eval::evaluate_line(text) {
        Ok(result) => str_to_cstr(&result),
        Err(e) => str_to_cstr(&format!("error: {}", e)),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_write_document(path: *const c_char, bytes: *const u8, len: usize) -> *mut c_char {
    let Some(path) = (unsafe { cstr_to_str(path) }) else { return str_to_cstr("The path is not valid UTF-8.") };
    let bytes = match bytes.is_null() {
        true => &[][..],
        false => unsafe { std::slice::from_raw_parts(bytes, len) },
    };
    match persist::write_document(Path::new(path), bytes) {
        Ok(()) => std::ptr::null_mut(),
        Err(refused) => str_to_cstr(&refused.to_string()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_follow_title(path: *const c_char, text: *const c_char, followed: *mut *mut c_char) -> *mut c_char {
    let (Some(path), Some(text)) = (unsafe { cstr_to_str(path) }, unsafe { cstr_to_str(text) }) else {
        return str_to_cstr("The path or the text is not valid UTF-8.");
    };
    match persist::follow_title(Path::new(path), persist::title_of(text)) {
        Ok(dest) => {
            unsafe { *followed = str_to_cstr(&dest.display().to_string()) };
            std::ptr::null_mut()
        }
        Err(refused) => str_to_cstr(&refused.to_string()),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_adopt_title(open: *const c_char, disk: *const c_char) -> *mut c_char {
    let (Some(open), Some(disk)) = (unsafe { cstr_to_str(open) }, unsafe { cstr_to_str(disk) }) else {
        return std::ptr::null_mut();
    };
    match persist::adopt_title(open, disk) {
        Some(adopted) => str_to_cstr(&adopted),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_new_document_path(folder: *const c_char, text: *const c_char) -> *mut c_char {
    let (Some(folder), Some(text)) = (unsafe { cstr_to_str(folder) }, unsafe { cstr_to_str(text) }) else {
        return std::ptr::null_mut();
    };
    str_to_cstr(&persist::new_document_path(Path::new(folder), text).display().to_string())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_doc_load(path: *const c_char) -> *mut AcordDoc {
    let path = match unsafe { cstr_to_str(path) } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    match persist::load_from_file(Path::new(path)) {
        Ok(text) => {
            let mut doc = AcordDoc::new();
            doc.set_text(&text);
            Box::into_raw(Box::new(doc))
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_cache_save(doc: *const AcordDoc) -> *mut c_char {
    let doc = match unsafe { doc.as_ref() } {
        Some(d) => d,
        None => return std::ptr::null_mut(),
    };
    let uuid = doc.uuid.clone();
    match persist::cache_save(&uuid, &doc.text) {
        Ok(_) => str_to_cstr(&uuid),
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_record_autosave(uuid: *const c_char, text: *const c_char) -> bool {
    let (Some(uuid), Some(text)) =
        (unsafe { cstr_to_str(uuid) }, unsafe { cstr_to_str(text) }) else { return false };
    persist::record_autosave(uuid, text).is_ok()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_record_save(uuid: *const c_char, text: *const c_char) -> bool {
    let (Some(uuid), Some(text)) =
        (unsafe { cstr_to_str(uuid) }, unsafe { cstr_to_str(text) }) else { return false };
    persist::record_save(uuid, text).unwrap_or(false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_revisions(uuid: *const c_char) -> *mut c_char {
    let Some(uuid) = (unsafe { cstr_to_str(uuid) }) else { return str_to_cstr("[]") };
    let json = serde_json::to_string(&persist::revisions(uuid)).unwrap_or_else(|_| "[]".into());
    str_to_cstr(&json)
}

#[unsafe(no_mangle)]
pub extern "C" fn acord_unsaved_autosaves() -> *mut c_char {
    let json = serde_json::to_string(&persist::unsaved_autosaves())
        .unwrap_or_else(|_| "[]".into());
    str_to_cstr(&json)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_forget_document(uuid: *const c_char) -> bool {
    let Some(uuid) = (unsafe { cstr_to_str(uuid) }) else { return false };
    persist::forget_document(uuid).is_ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn acord_new_document_id() -> *mut c_char {
    str_to_cstr(&persist::new_document_id())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_cache_load(uuid: *const c_char) -> *mut AcordDoc {
    let uuid = match unsafe { cstr_to_str(uuid) } {
        Some(s) => s,
        None => return std::ptr::null_mut(),
    };
    match persist::cache_load(uuid) {
        Ok(text) => {
            let mut doc = AcordDoc::with_uuid(uuid.to_string());
            doc.set_text(&text);
            Box::into_raw(Box::new(doc))
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn acord_list_notes() -> *mut c_char {
    let notes = persist::list_notes();
    let json = serde_json::to_string(&notes).unwrap_or_else(|_| "[]".into());
    str_to_cstr(&json)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_highlight(source: *const c_char, lang: *const c_char) -> *mut c_char {
    let source = match unsafe { cstr_to_str(source) } {
        Some(s) => s,
        None => return str_to_cstr("[]"),
    };
    let lang = match unsafe { cstr_to_str(lang) } {
        Some(s) => s,
        None => return str_to_cstr("[]"),
    };
    let spans = highlight::highlight_source(source, lang);
    let json = serde_json::to_string(&spans).unwrap_or_else(|_| "[]".into());
    str_to_cstr(&json)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_free_string(s: *mut c_char) {
    if s.is_null() { return; }
    unsafe { drop(CString::from_raw(s)); }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_needs_merge(
    baseline_modified: f64,
    baseline_text: *const c_char,
    disk_modified: f64,
    disk_text: *const c_char,
    open_text: *const c_char,
) -> bool {
    let (Some(baseline), Some(disk), Some(open)) =
        (unsafe { cstr_to_str(baseline_text) }, unsafe { cstr_to_str(disk_text) }, unsafe { cstr_to_str(open_text) })
    else {
        return false;
    };
    crate::merge::needs_merge(baseline_modified, baseline, disk_modified, disk, open)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn acord_conflict_sibling(path: *const c_char, keeps_acord: bool) -> *mut c_char {
    let Some(path) = (unsafe { cstr_to_str(path) }) else { return std::ptr::null_mut() };
    let tag = match keeps_acord {
        true => crate::merge::ACORD_TAG,
        false => crate::merge::DISK_TAG,
    };
    str_to_cstr(&crate::merge::sibling(Path::new(path), tag).display().to_string())
}

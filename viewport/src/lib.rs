//! iced+wgpu editor surface, supporting widgets, and C-FFI entry points.

use std::ffi::{c_char, c_void, CStr, CString};

/// prefixed eprintln on iOS debug builds; compiles away otherwise.
#[macro_export]
macro_rules! ios_dlog {
    ($($arg:tt)*) => {{
        #[cfg(all(debug_assertions, target_os = "ios"))]
        {
            eprintln!("[viewport {}:{}] {}", file!(), line!(), format!($($arg)*));
        }
    }};
}

pub mod block;
pub mod blocks;
pub mod bridge;
pub mod browser;
pub mod color_picker;
pub mod editor;
pub(crate) mod gpu;
pub mod handle;
pub mod heading_block;
pub mod hr_block;
pub mod math;
pub mod module;
pub mod oklab;
pub mod palette;
pub mod pane_handle;
pub mod panes;
pub mod print;
pub mod selection;
pub mod sidecar;
pub mod disk;
pub mod syntax;
pub mod table_block;
pub mod text_block;
pub mod text_widget;
pub mod tree_block;
pub mod widgets;
pub mod embed;
pub mod fonts;
pub mod spacing;

pub use acord_core::*;

// curated re-exports for downstream apps that want to pull individual pieces.
pub use crate::block::{Block, BlockCommand, LayeredView, ViewCtx};
pub use crate::editor::{EditorState, Message, Notice, RenderMode, ShellAction, Spore};
pub use crate::palette::{Palette, current as current_palette, set_theme as set_palette_theme};
pub use crate::pane_handle::PanesHandle;
pub use crate::panes::{Axis, Control, Layout, PaneEvent, Panes, Share};
pub use crate::selection::{BlockId, InnerPath, NodePath, Selection, TextPos};
pub use crate::syntax::{SyntaxHighlight, SyntaxHighlighter, SyntaxRules, SyntaxSettings};
pub use crate::text_widget::{Content, TextEditor};

use iced_runtime::user_interface;
use iced_wgpu::core::Event;

#[allow(dead_code)]
pub struct ViewportHandle {
    gpu: crate::gpu::Gpu,
    cache: user_interface::Cache,
    pub state: EditorState,
    pub events: Vec<Event>,
    cursor: iced_wgpu::core::mouse::Cursor,
    /// dirty flag gating vsync frame presentation
    pub needs_redraw: bool,
}

/// writes panics to stderr and ~/.acord/crash.log with full backtraces.
fn install_panic_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let prior = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            use std::io::Write;
            let bt = std::backtrace::Backtrace::force_capture();
            let header = "===== ACORD RUST PANIC =====";
            let footer = "============================";
            {
                let mut err = std::io::stderr().lock();
                let _ = writeln!(err, "{}", header);
                let _ = writeln!(err, "{}", info);
                let _ = writeln!(err, "{}", bt);
                let _ = writeln!(err, "{}", footer);
                let _ = err.flush();
            }
            if let Some(home) = dirs::home_dir() {
                let dir = home.join(".acord");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join("crash.log");
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true).append(true).open(&path)
                {
                    let _ = writeln!(f, "{} {}", header, chrono_now());
                    let _ = writeln!(f, "{}", info);
                    let _ = writeln!(f, "{}", bt);
                    let _ = writeln!(f, "{}", footer);
                }
            }
            prior(info);
        }));
    });
}

/// epoch-seconds timestamp for the crash log header.
fn chrono_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| format!("(epoch {}s)", d.as_secs()))
        .unwrap_or_else(|_| String::from("(time unavailable)"))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_create(
    nsview: *mut c_void,
    width: f32,
    height: f32,
    scale: f32,
) -> *mut ViewportHandle {
    install_panic_hook();
    ios_dlog!("viewport_create: w={width} h={height} scale={scale} font={:?}", crate::fonts::TEXT_FONT);
    if nsview.is_null() {
        ios_dlog!("viewport_create: nsview NULL — bailing");
        return std::ptr::null_mut();
    }
    match unsafe { handle::create(nsview, width, height, scale) } {
        Some(h) => {
            ios_dlog!("viewport_create: ok — surface ready");
            Box::into_raw(Box::new(h))
        }
        None => {
            ios_dlog!("viewport_create: handle::create returned None");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_destroy(handle: *mut ViewportHandle) {
    if handle.is_null() {
        return;
    }
    unsafe {
        drop(Box::from_raw(handle));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_render(handle: *mut ViewportHandle) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    handle::render(h);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_resize(
    handle: *mut ViewportHandle,
    width: f32,
    height: f32,
    scale: f32,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    handle::resize(h, width, height, scale);
    h.state.viewport_size = (width, height);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_mouse_event(
    handle: *mut ViewportHandle,
    x: f32,
    y: f32,
    button: u8,
    pressed: bool,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    bridge::push_mouse_event(h, x, y, button, pressed);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_key_event(
    handle: *mut ViewportHandle,
    key: u32,
    modifiers: u32,
    pressed: bool,
    text: *const c_char,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    let text_str = if text.is_null() {
        None
    } else {
        Some(unsafe { std::ffi::CStr::from_ptr(text) }.to_string_lossy())
    };
    bridge::push_key_event(h, key, modifiers, pressed, text_str.as_deref());
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_scroll_event(
    handle: *mut ViewportHandle,
    x: f32,
    y: f32,
    delta_x: f32,
    delta_y: f32,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    bridge::push_scroll_event(h, x, y, delta_x, delta_y);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_text(handle: *mut ViewportHandle, text: *const c_char) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    let s = match text.is_null() {
        true => "",
        false => match unsafe { CStr::from_ptr(text) }.to_str() {
            Ok(s) => s,
            Err(_) => return,
        },
    };
    h.state.load_doc(s);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_open_conflict(
    handle: *mut ViewportHandle,
    base: *const c_char,
    acord: *const c_char,
    disk: *const c_char,
) {
    let Some(h) = (unsafe { handle.as_mut() }) else { return };
    let text = |p: *const c_char| match p.is_null() {
        true => Some(""),
        false => unsafe { CStr::from_ptr(p) }.to_str().ok(),
    };
    let (Some(base), Some(acord), Some(disk)) = (text(base), text(acord), text(disk)) else { return };
    h.state.open_conflict(base, acord, disk);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_settle_conflict(handle: *mut ViewportHandle, refused: *const c_char) {
    let Some(h) = (unsafe { handle.as_mut() }) else { return };
    let refused = match refused.is_null() {
        true => None,
        false => Some(unsafe { CStr::from_ptr(refused) }.to_string_lossy().into_owned()),
    };
    h.state.settle_conflict(refused);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_has_conflict(handle: *mut ViewportHandle) -> bool {
    unsafe { handle.as_ref() }.is_some_and(|h| h.state.has_conflict())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_lang(handle: *mut ViewportHandle, ext: *const c_char) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    if ext.is_null() {
        h.state.lang = None;
        h.state.source_file = false;
    } else {
        let s = unsafe { CStr::from_ptr(ext) }.to_str().unwrap_or("");
        h.state.set_lang_from_ext(s);
    }
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_get_text(handle: *mut ViewportHandle) -> *mut c_char {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return std::ptr::null_mut(),
    };
    match CString::new(h.state.save_doc()) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_free_string(s: *mut c_char) {
    if s.is_null() { return; }
    unsafe { drop(CString::from_raw(s)); }
}

/// returns the archive zip bytes or null; writes the length to len_out.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_take_sidecar_bytes(
    handle: *mut ViewportHandle,
    len_out: *mut usize,
) -> *mut u8 {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => {
            if !len_out.is_null() { unsafe { *len_out = 0; } }
            return std::ptr::null_mut();
        }
    };
    let bytes = match h.state.save_sidecar_bytes() {
        Some(b) => b,
        None => {
            if !len_out.is_null() { unsafe { *len_out = 0; } }
            return std::ptr::null_mut();
        }
    };
    let mut boxed = bytes.into_boxed_slice();
    if !len_out.is_null() { unsafe { *len_out = boxed.len(); } }
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    ptr
}

/// applies archive zip bytes back into the document.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_apply_sidecar_bytes(
    handle: *mut ViewportHandle,
    bytes: *const u8,
    len: usize,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    if bytes.is_null() || len == 0 { return; }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    h.state.apply_sidecar_bytes(slice);
    h.needs_redraw = true;
}

/// frees byte buffers returned by viewport_take_sidecar_bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_bundled_font(index: usize, len_out: *mut usize) -> *mut u8 {
    let Some(sfnt) = fonts::decoded(index) else {
        if !len_out.is_null() { unsafe { *len_out = 0; } }
        return std::ptr::null_mut();
    };
    let mut boxed = sfnt.into_boxed_slice();
    if !len_out.is_null() { unsafe { *len_out = boxed.len(); } }
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 { return; }
    unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len))); }
}

/// renders the document to PDF bytes; free with viewport_free_bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_render_pdf(
    handle: *mut ViewportHandle,
    title: *const c_char,
    out_len: *mut usize,
) -> *mut u8 {
    if out_len.is_null() {
        return std::ptr::null_mut();
    }
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => {
            unsafe { *out_len = 0; }
            return std::ptr::null_mut();
        }
    };
    let title_str = if title.is_null() {
        "Acord Document".to_string()
    } else {
        unsafe { CStr::from_ptr(title) }.to_string_lossy().into_owned()
    };
    let bytes = print::render_pdf(&h.state, &title_str);
    if bytes.is_empty() {
        unsafe { *out_len = 0; }
        return std::ptr::null_mut();
    }
    let len = bytes.len();
    let boxed = bytes.into_boxed_slice();
    let ptr = Box::into_raw(boxed) as *mut u8;
    unsafe { *out_len = len; }
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_theme(handle: *mut ViewportHandle, name: *const c_char) {
    let s = if name.is_null() {
        "mocha"
    } else {
        unsafe { CStr::from_ptr(name) }.to_str().unwrap_or("mocha")
    };
    palette::set_theme(s);
    if let Some(h) = unsafe { handle.as_mut() } {
        h.needs_redraw = true;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_line_indicator(handle: *mut ViewportHandle, mode: *const c_char) {
    let s = if mode.is_null() {
        "on"
    } else {
        unsafe { CStr::from_ptr(mode) }.to_str().unwrap_or("on")
    };
    if let Some(h) = unsafe { handle.as_mut() } {
        h.state.line_indicator = editor::LineIndicator::from_name(s);
        h.needs_redraw = true;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_gutter_rainbow(handle: *mut ViewportHandle, enabled: bool) {
    if let Some(h) = unsafe { handle.as_mut() } {
        h.state.gutter_rainbow = enabled;
        h.needs_redraw = true;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_auto_pair_flags(handle: *mut ViewportHandle, flags: u32) {
    editor::auto_pair::set_flags(flags as u8);
    if let Some(h) = unsafe { handle.as_mut() } {
        h.needs_redraw = true;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn viewport_get_auto_pair_flags() -> u32 {
    editor::auto_pair::flags() as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_send_command(handle: *mut ViewportHandle, command: u32) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    match command {
        1 => h.state.update(editor::Message::ToggleBold),
        2 => h.state.update(editor::Message::ToggleItalic),
        3 => h.state.update(editor::Message::InsertTable),
        4 => h.state.update(editor::Message::SmartEval),
        5 => h.state.update(editor::Message::Evaluate),
        6 => h.state.update(editor::Message::TogglePreview),
        7 => h.state.update(editor::Message::ZoomIn),
        8 => h.state.update(editor::Message::ZoomOut),
        9 => h.state.update(editor::Message::ZoomReset),
        // 11 = live, 12 = editor, 13 = view
        11 => h.state.update(editor::Message::SetRenderMode(editor::RenderMode::Live)),
        12 => h.state.update(editor::Message::SetRenderMode(editor::RenderMode::Editor)),
        13 => h.state.update(editor::Message::SetRenderMode(editor::RenderMode::View)),
        16 => h.state.settings_open = !h.state.settings_open,
        17 => h.state.update(editor::Message::SetLayoutMode(editor::LayoutMode::Free)),
        18 => h.state.update(editor::Message::SetLayoutMode(editor::LayoutMode::Relative)),
        19 => h.state.update(editor::Message::SetLayoutMode(editor::LayoutMode::Anchored)),
        20 => h.state.update(editor::Message::ToggleSnapping),
        _ => return,
    };
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_settings_view(
    handle: *mut ViewportHandle,
    theme_mode: *const c_char,
    line_indicator: *const c_char,
    gutter_rainbow: bool,
    auto_save_dir: *const c_char,
    unsaved_on_quit: *const c_char,
) {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return,
    };
    let read = |p: *const c_char| -> String {
        if p.is_null() { return String::new(); }
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    };
    h.state.settings_view = editor::SettingsView {
        theme_mode: read(theme_mode),
        line_indicator: read(line_indicator),
        gutter_rainbow,
        auto_save_dir: read(auto_save_dir),
        unsaved_on_quit: (!unsaved_on_quit.is_null()).then(|| read(unsaved_on_quit)),
    };
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_set_review(handle: *mut ViewportHandle, position: usize, count: usize, saved: bool) {
    let Some(h) = (unsafe { handle.as_mut() }) else { return };
    let review = (count > 0).then_some(editor::Review { position, count, saved });
    h.state.set_review(review);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_take_shell_action(handle: *mut ViewportHandle) -> *mut c_char {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return std::ptr::null_mut(),
    };
    let Some(action) = h.state.take_pending_shell_action() else {
        return std::ptr::null_mut();
    };
    let s = match action {
        editor::ShellAction::NewNote => "new_note".to_string(),
        editor::ShellAction::Open => "open".to_string(),
        editor::ShellAction::Save => "save".to_string(),
        editor::ShellAction::SaveAs => "save_as".to_string(),
        editor::ShellAction::Quit => "quit".to_string(),
        editor::ShellAction::Settings => "settings".to_string(),
        editor::ShellAction::Print => "print".to_string(),
        editor::ShellAction::ToggleBrowser => "toggle_browser".to_string(),
        editor::ShellAction::SetThemeMode(v) => format!("set_theme_mode:{}", v),
        editor::ShellAction::SetLineIndicator(v) => format!("set_line_indicator:{}", v),
        editor::ShellAction::SetGutterRainbow(b) => format!("set_gutter_rainbow:{}", b),
        editor::ShellAction::SetUnsavedOnQuit(v) => format!("set_unsaved_on_quit:{}", v),
        editor::ShellAction::Review(step) => format!("review:{}", step.tag()),
        editor::ShellAction::PickAutoSaveDir => "pick_auto_save_dir".to_string(),
        editor::ShellAction::Resolved { choice, conflicted: true } => format!("resolve:{}_conflicted", choice.tag()),
        editor::ShellAction::Resolved { choice, conflicted: false } => format!("resolve:{}", choice.tag()),
    };
    CString::new(s).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

use browser::BrowserHandle;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_create(
    nsview: *mut c_void,
    width: f32,
    height: f32,
    scale: f32,
    notes_dir: *const c_char,
) -> *mut BrowserHandle {
    if nsview.is_null() || notes_dir.is_null() { return std::ptr::null_mut(); }
    let dir = match unsafe { CStr::from_ptr(notes_dir) }.to_str() {
        Ok(s) => std::path::PathBuf::from(s),
        Err(_) => return std::ptr::null_mut(),
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        match unsafe { browser::handle::create_from_native(nsview, width, height, scale, dir) } {
            Some(h) => Box::into_raw(Box::new(h)),
            None => std::ptr::null_mut(),
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (width, height, scale, dir);
        std::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_destroy(handle: *mut BrowserHandle) {
    if handle.is_null() { return; }
    unsafe { drop(Box::from_raw(handle)); }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_render(handle: *mut BrowserHandle) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    browser::handle::render(h);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_resize(handle: *mut BrowserHandle, width: f32, height: f32, scale: f32) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    browser::handle::resize(h, width, height, scale);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_mouse_event(handle: *mut BrowserHandle, x: f32, y: f32, button: u8, pressed: bool) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    browser::handle::push_mouse_move(h, x, y);
    if button != 255 {
        browser::handle::push_mouse_button(h, button, pressed);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_scroll_event(handle: *mut BrowserHandle, delta_x: f32, delta_y: f32) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    browser::handle::push_scroll(h, delta_x, delta_y);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_key_event(
    handle: *mut BrowserHandle,
    key: u32,
    modifiers: u32,
    pressed: bool,
    text: *const c_char,
) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    let text_str = if text.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(text) }.to_string_lossy())
    };
    browser::handle::push_key_native(h, key, modifiers, pressed, text_str.as_deref());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_take_pending_open(handle: *mut BrowserHandle) -> *mut c_char {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return std::ptr::null_mut() };
    let Some(path) = browser::handle::take_pending_open(h) else { return std::ptr::null_mut() };
    let s = path.to_string_lossy().into_owned();
    CString::new(s).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// count of staged clipboard writes awaiting the shell.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_pending_copy_count(handle: *mut BrowserHandle) -> u32 {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return 0 };
    h.state.pending_copy.len() as u32
}

/// returns the staged clipboard write at the index, or null when out of range.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_pending_copy_item(handle: *mut BrowserHandle, index: u32) -> *mut c_char {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return std::ptr::null_mut() };
    let Some(s) = h.state.pending_copy.get(index as usize) else { return std::ptr::null_mut() };
    CString::new(s.clone()).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// drops the staged clipboard writes once the shell has read them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_clear_pending_copy(handle: *mut BrowserHandle) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    h.state.pending_copy.clear();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_refresh(handle: *mut BrowserHandle) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    browser::handle::refresh(h);
}

/// dispatches a zoom command into the browser scale state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_send_command(handle: *mut BrowserHandle, command: u32) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    let msg = match command {
        7 => browser::BrowserMessage::ScaleUp,
        8 => browser::BrowserMessage::ScaleDown,
        9 => browser::BrowserMessage::ScaleReset,
        10 => browser::BrowserMessage::NewDocument,
        _ => return,
    };
    h.state.update(msg);
    h.needs_redraw = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_moved_count(handle: *mut BrowserHandle) -> u32 {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return 0 };
    h.state.moved.len() as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_moved_item(handle: *mut BrowserHandle, index: u32, destination: bool) -> *mut c_char {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return std::ptr::null_mut() };
    let Some((from, to)) = h.state.moved.get(index as usize) else { return std::ptr::null_mut() };
    let path = if destination { to } else { from };
    CString::new(path.to_string_lossy().into_owned()).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_clear_moved(handle: *mut BrowserHandle) {
    let h = match unsafe { handle.as_mut() } { Some(h) => h, None => return };
    h.state.moved.clear();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn browser_followed_path(path: *const c_char, from: *const c_char, to: *const c_char) -> *mut c_char {
    if path.is_null() || from.is_null() || to.is_null() { return std::ptr::null_mut(); }
    let [path, from, to] = [path, from, to].map(|p| std::path::PathBuf::from(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()));
    let Some(followed) = browser::model::followed(&path, &from, &to) else { return std::ptr::null_mut() };
    CString::new(followed.to_string_lossy().into_owned()).map(|c| c.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_render_mode(handle: *mut ViewportHandle) -> u32 {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return 0,
    };
    match h.state.render_mode {
        editor::RenderMode::Live => 0,
        editor::RenderMode::Editor => 1,
        editor::RenderMode::View => 2,
    }
}

/// returns 0 for free, 1 for relative, 2 for anchored layout mode.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_layout_mode(handle: *mut ViewportHandle) -> u32 {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return 0,
    };
    match h.state.default_object_mode {
        editor::LayoutMode::Free => 0,
        editor::LayoutMode::Relative => 1,
        editor::LayoutMode::Anchored => 2,
    }
}

/// returns true when 0.25-line snapping is on for drags and resizes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn viewport_snapping(handle: *mut ViewportHandle) -> bool {
    let h = match unsafe { handle.as_mut() } {
        Some(h) => h,
        None => return false,
    };
    h.state.snapping
}

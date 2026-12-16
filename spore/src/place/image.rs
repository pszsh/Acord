use std::collections::HashMap;
use std::ffi::{CStr, CString};

const LC_SEGMENT_64: u32 = 0x19;
const LC_SYMTAB: u32 = 0x2;
const N_STAB: u8 = 0xe0;
const N_TYPE: u8 = 0x0e;
const N_SECT: u8 = 0x0e;
const N_PEXT: u8 = 0x10;
const N_EXT: u8 = 0x01;
const S_ATTR_PURE_INSTRUCTIONS: u32 = 0x8000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    Exported,
    Linked,
    Local,
}

#[derive(Clone, Copy, Debug)]
pub struct Found {
    pub address: usize,
    pub reach: Reach,
    pub code: bool,
}

pub struct Image {
    pub start: usize,
    pub end: usize,
    symbols: HashMap<String, Found>,
}

unsafe extern "C" {
    fn _dyld_image_count() -> u32;
    fn _dyld_get_image_header(index: u32) -> *const u8;
    fn _dyld_get_image_vmaddr_slide(index: u32) -> isize;
    fn _dyld_get_image_name(index: u32) -> *const std::ffi::c_char;
}

unsafe fn u32_at(at: usize) -> u32 {
    unsafe { (at as *const u32).read_unaligned() }
}

unsafe fn u64_at(at: usize) -> u64 {
    unsafe { (at as *const u64).read_unaligned() }
}

unsafe fn segment_name(at: usize) -> String {
    let raw = unsafe { std::slice::from_raw_parts(at as *const u8, 16) };
    let end = raw.iter().position(|b| *b == 0).unwrap_or(16);
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

struct Linkedit {
    address: u64,
    offset: u64,
}

fn rank(reach: Reach) -> u8 {
    match reach {
        Reach::Exported => 2,
        Reach::Linked => 1,
        Reach::Local => 0,
    }
}

impl Image {
    pub fn loaded_from(path: &std::path::Path) -> Result<Image, String> {
        let wanted = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let count = unsafe { _dyld_image_count() };
        for index in 0..count {
            let name = unsafe { CStr::from_ptr(_dyld_get_image_name(index)) };
            let Ok(name) = name.to_str() else { continue };
            if std::fs::canonicalize(name).is_ok_and(|loaded| loaded == wanted) {
                let header = unsafe { _dyld_get_image_header(index) } as usize;
                let slide = unsafe { _dyld_get_image_vmaddr_slide(index) };
                return Ok(unsafe { Image::read(header, slide) });
            }
        }
        Err(format!("{} is not loaded", path.display()))
    }

    pub fn containing(address: usize) -> Result<Image, String> {
        let count = unsafe { _dyld_image_count() };
        for index in 0..count {
            let header = unsafe { _dyld_get_image_header(index) } as usize;
            let slide = unsafe { _dyld_get_image_vmaddr_slide(index) };
            let image = unsafe { Image::read(header, slide) };
            if (image.start..image.end).contains(&address) {
                return Ok(image);
            }
        }
        Err(format!("no loaded image holds the address {address:#x}"))
    }

    unsafe fn read(header: usize, slide: isize) -> Image {
        let commands = unsafe { u32_at(header + 16) } as usize;
        let mut at = header + 32;
        let (mut start, mut end) = (usize::MAX, 0);
        let mut code_sections = Vec::new();
        let mut linkedit = None;
        let mut symtab = None;
        for _ in 0..commands {
            let (command, size) = unsafe { (u32_at(at), u32_at(at + 4) as usize) };
            match command {
                LC_SEGMENT_64 => {
                    let name = unsafe { segment_name(at + 8) };
                    let (address, length, offset) = unsafe { (u64_at(at + 24), u64_at(at + 32), u64_at(at + 40)) };
                    if name != "__PAGEZERO" {
                        start = start.min((address as isize + slide) as usize);
                        end = end.max((address as isize + slide) as usize + length as usize);
                    }
                    if name == "__LINKEDIT" {
                        linkedit = Some(Linkedit { address, offset });
                    }
                    let count = unsafe { u32_at(at + 64) } as usize;
                    for index in 0..count {
                        let flags = unsafe { u32_at(at + 72 + index * 80 + 64) };
                        code_sections.push(flags & S_ATTR_PURE_INSTRUCTIONS != 0);
                    }
                }
                LC_SYMTAB => symtab = Some(unsafe { (u32_at(at + 8) as u64, u32_at(at + 12) as usize, u32_at(at + 16) as u64) }),
                _ => {}
            }
            at += size;
        }
        let mut symbols: HashMap<String, Found> = HashMap::new();
        if let (Some(linkedit), Some((table, count, strings))) = (linkedit, symtab) {
            let mapped = |offset: u64| (linkedit.address as isize + slide) as usize + (offset - linkedit.offset) as usize;
            let (table, strings) = (mapped(table), mapped(strings));
            for index in 0..count {
                let entry = table + index * 16;
                let kind = unsafe { *((entry + 4) as *const u8) };
                if kind & N_STAB != 0 || kind & N_TYPE != N_SECT {
                    continue;
                }
                let section = unsafe { *((entry + 5) as *const u8) } as usize;
                let name = unsafe { CStr::from_ptr((strings + u32_at(entry) as usize) as *const std::ffi::c_char) };
                let reach = match (kind & N_EXT != 0, kind & N_PEXT != 0) {
                    (true, _) => Reach::Exported,
                    (false, true) => Reach::Linked,
                    (false, false) => Reach::Local,
                };
                let found = Found {
                    address: (unsafe { u64_at(entry + 8) } as isize + slide) as usize,
                    reach,
                    code: code_sections.get(section.wrapping_sub(1)).copied().unwrap_or(false),
                };
                let name = name.to_string_lossy().into_owned();
                match symbols.get(&name) {
                    Some(held) if rank(held.reach) >= rank(reach) => {}
                    _ => {
                        symbols.insert(name, found);
                    }
                }
            }
        }
        Image { start, end, symbols }
    }

    pub fn symbol(&self, name: &str) -> Option<Found> {
        self.symbols.get(name).copied()
    }
}

pub fn exported(name: &str) -> Option<usize> {
    let bare = CString::new(name.strip_prefix('_')?).ok()?;
    let address = unsafe { libc_dlsym(RTLD_DEFAULT, bare.as_ptr()) };
    (!address.is_null()).then_some(address as usize)
}

const RTLD_DEFAULT: *mut std::ffi::c_void = -2isize as *mut std::ffi::c_void;

unsafe extern "C" {
    #[link_name = "dlsym"]
    fn libc_dlsym(handle: *mut std::ffi::c_void, symbol: *const std::ffi::c_char) -> *mut std::ffi::c_void;
}

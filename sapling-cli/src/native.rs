use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use object::{Object, ObjectSymbol, SymbolScope};

use crate::building::Native;

const SEARCH_KINDS: [&str; 4] = ["native=", "all=", "dependency=", "crate="];

pub struct NativeLibrary {
    pub library: libloading::Library,
    pub addresses: HashMap<String, usize>,
}

pub fn loaded(native: &Native, into: &Path, needed: &[String]) -> Result<Option<NativeLibrary>, String> {
    if native.linked.is_empty() || needed.is_empty() {
        return Ok(None);
    }
    let mut libraries: Vec<PathBuf> = Vec::new();
    let mut frameworks: Vec<PathBuf> = Vec::new();
    for searched in &native.searched {
        match searched.strip_prefix("framework=") {
            Some(path) => frameworks.push(PathBuf::from(path)),
            None => libraries.push(PathBuf::from(SEARCH_KINDS.iter().find_map(|kind| searched.strip_prefix(kind)).unwrap_or(searched))),
        }
    }
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut archived: std::collections::HashSet<String> = std::collections::HashSet::new();
    for linked in &native.linked {
        let (kind, name) = match linked.split_once('=') {
            Some((kind, name)) => (kind.split(':').next().unwrap_or(kind), name),
            None => ("dylib", linked.as_str()),
        };
        let name = name.split(':').next().unwrap_or(name);
        let arg = match kind {
            "static" => {
                let archive = format!("lib{name}.a");
                let found = libraries.iter().map(|dir| dir.join(&archive)).find(|path| path.is_file()).ok_or_else(|| {
                    format!("the tested code links the static library {name}, and no search path holds {archive}")
                })?;
                archived.extend(archive_symbols(&found)?);
                vec![found.display().to_string()]
            }
            "framework" => vec!["-framework".to_string(), name.to_string()],
            _ => vec![format!("-l{name}")],
        };
        if !groups.contains(&arg) {
            groups.push(arg);
        }
    }
    let args: Vec<String> = groups.into_iter().flatten().collect();
    let mut hasher = DefaultHasher::new();
    native.hash(&mut hasher);
    needed.hash(&mut hasher);
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    let out = into.join(format!("native-{:016x}.{}", hasher.finish(), std::env::consts::DLL_EXTENSION));
    if !out.is_file() {
        let mut linking = std::process::Command::new("cc");
        linking.args(shared_library()).arg("-o").arg(&out);
        linking.args(needed.iter().filter(|name| archived.contains(&kept_by_name_symbol(name))).map(|name| kept_by_name(name)));
        linking.args(libraries.iter().map(|dir| format!("-L{}", dir.display())));
        linking.args(frameworks.iter().map(|dir| format!("-F{}", dir.display())));
        linking.args(&args);
        let linked = linking.output().map_err(|e| format!("cc would not start: {e}"))?;
        if !linked.status.success() {
            return Err(format!("linking the tested code's native libraries failed:\n{}", String::from_utf8_lossy(&linked.stderr).trim_end()));
        }
    }
    let (library, handle) = opened(&out)?;
    let addresses = placed(&out, handle, needed)?;
    Ok(Some(NativeLibrary { library, addresses }))
}

fn placed(path: &Path, handle: usize, needed: &[String]) -> Result<HashMap<String, usize>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file = object::File::parse(&*bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let prefix = if file.format() == object::BinaryFormat::MachO { "_" } else { "" };
    let defined: Vec<(String, u64, SymbolScope)> = file
        .symbols()
        .filter(|symbol| symbol.is_definition())
        .filter_map(|symbol| Some((symbol.name().ok()?.to_string(), symbol.address(), symbol.scope())))
        .collect();
    let slide = slide_of(path, handle)?;
    let mut table: HashMap<&str, (u64, SymbolScope)> = HashMap::new();
    for (name, at, scope) in &defined {
        let wider = table.get(name.as_str()).is_none_or(|(_, held)| *held == SymbolScope::Compilation);
        if wider {
            table.insert(name.as_str(), (*at, *scope));
        }
    }
    let table: HashMap<&str, u64> = table.into_iter().map(|(name, (at, _))| (name, at)).collect();
    Ok(needed
        .iter()
        .filter_map(|name| table.get(format!("{prefix}{name}").as_str()).map(|&at| (name.clone(), slide.wrapping_add(at as usize))))
        .collect())
}

#[cfg(target_vendor = "apple")]
fn slide_of(path: &Path, _handle: usize) -> Result<usize, String> {
    unsafe extern "C" {
        fn _dyld_image_count() -> u32;
        fn _dyld_get_image_name(image: u32) -> *const std::ffi::c_char;
        fn _dyld_get_image_vmaddr_slide(image: u32) -> isize;
    }
    let wanted = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    for image in 0..unsafe { _dyld_image_count() } {
        let name = unsafe { _dyld_get_image_name(image) };
        if name.is_null() {
            continue;
        }
        let named = Path::new(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(unsafe { std::ffi::CStr::from_ptr(name) }.to_bytes()));
        if named.canonicalize().is_ok_and(|named| named == wanted) {
            return Ok(unsafe { _dyld_get_image_vmaddr_slide(image) } as usize);
        }
    }
    Err(format!("{} is not among the loaded images", path.display()))
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn slide_of(path: &Path, handle: usize) -> Result<usize, String> {
    #[repr(C)]
    struct LinkMap {
        l_addr: usize,
    }
    unsafe extern "C" {
        fn dlinfo(handle: *mut std::ffi::c_void, request: i32, info: *mut std::ffi::c_void) -> i32;
    }
    const RTLD_DI_LINKMAP: i32 = 2;
    let mut map: *const LinkMap = std::ptr::null();
    match unsafe { dlinfo(handle as *mut std::ffi::c_void, RTLD_DI_LINKMAP, &mut map as *mut _ as *mut std::ffi::c_void) } {
        0 if !map.is_null() => Ok(unsafe { (*map).l_addr }),
        _ => Err(format!("{} gave no load address", path.display())),
    }
}

#[cfg(windows)]
fn slide_of(path: &Path, _handle: usize) -> Result<usize, String> {
    Err(format!("{}: native libraries are not placed on Windows yet", path.display()))
}

#[cfg(target_vendor = "apple")]
fn shared_library() -> Vec<String> {
    vec!["-dynamiclib".to_string(), "-Wl,-undefined,dynamic_lookup".to_string()]
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn shared_library() -> Vec<String> {
    vec!["-shared".to_string()]
}

#[cfg(windows)]
fn shared_library() -> Vec<String> {
    vec!["-shared".to_string()]
}

fn archive_symbols(path: &Path) -> Result<Vec<String>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let archive = object::read::archive::ArchiveFile::parse(&*bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut names = Vec::new();
    if let Some(symbols) = archive.symbols().map_err(|e| format!("{}: {e}", path.display()))? {
        for symbol in symbols {
            let symbol = symbol.map_err(|e| format!("{}: {e}", path.display()))?;
            names.push(String::from_utf8_lossy(symbol.name()).into_owned());
        }
    }
    Ok(names)
}

#[cfg(target_vendor = "apple")]
fn kept_by_name_symbol(name: &str) -> String {
    format!("_{name}")
}

#[cfg(not(target_vendor = "apple"))]
fn kept_by_name_symbol(name: &str) -> String {
    name.to_string()
}

#[cfg(target_vendor = "apple")]
fn kept_by_name(name: &str) -> String {
    format!("-Wl,-u,_{name}")
}

#[cfg(not(target_vendor = "apple"))]
fn kept_by_name(name: &str) -> String {
    format!("-Wl,-u,{name}")
}

#[cfg(unix)]
fn opened(path: &Path) -> Result<(libloading::Library, usize), String> {
    use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_LAZY};
    let library = unsafe { Library::open(Some(path), RTLD_LAZY | RTLD_GLOBAL) }.map_err(|e| format!("{}: {e}", path.display()))?;
    let handle = library.into_raw();
    Ok((unsafe { Library::from_raw(handle) }.into(), handle as usize))
}

#[cfg(windows)]
fn opened(path: &Path) -> Result<(libloading::Library, usize), String> {
    unsafe { libloading::Library::new(path) }.map(|library| (library, 0)).map_err(|e| format!("{}: {e}", path.display()))
}

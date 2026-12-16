use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex};

use cargo_util_terminal::Shell;

use crate::style::Style;

pub const ANSWERING: &str = "SPORE_ANSWERS";

#[derive(Clone)]
pub enum Words {
    Terminal,
    Kept(Arc<Mutex<Vec<u8>>>),
}

#[derive(Clone)]
pub struct Call {
    pub here: PathBuf,
    pub words: Words,
    pub spore: PathBuf,
    pub unset: Vec<String>,
    pub added: Vec<(String, OsString)>,
}

pub fn own_executable() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("spore could not find its own executable: {e}"))
}

pub fn answering_spore() -> Result<PathBuf, String> {
    match image::holds_main() {
        true => own_executable(),
        false => installed_spore(),
    }
}

#[cfg(target_os = "macos")]
mod image {
    unsafe extern "C" {
        fn _dyld_get_image_header(image_index: u32) -> *const libc::c_void;
    }

    pub fn holds_main() -> bool {
        let mut found: libc::Dl_info = unsafe { std::mem::zeroed() };
        let here = holds_main as *const libc::c_void;
        let read = unsafe { libc::dladdr(here, &mut found) };
        assert!(read != 0, "dladdr finds the image holding spore's own code");
        found.dli_fbase.cast_const() == unsafe { _dyld_get_image_header(0) }
    }
}

#[cfg(target_os = "linux")]
mod image {
    fn base_of(address: *const libc::c_void) -> *mut libc::c_void {
        let mut found: libc::Dl_info = unsafe { std::mem::zeroed() };
        let read = unsafe { libc::dladdr(address, &mut found) };
        assert!(read != 0, "dladdr finds the image holding {address:?}");
        found.dli_fbase
    }

    pub fn holds_main() -> bool {
        let entry = unsafe { libc::getauxval(libc::AT_ENTRY) } as *const libc::c_void;
        base_of(holds_main as *const libc::c_void) == base_of(entry)
    }
}

#[cfg(windows)]
mod image {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW, GetModuleHandleW,
    };

    pub fn holds_main() -> bool {
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let read = unsafe { GetModuleHandleExW(flags, holds_main as *const u16, &mut module) };
        assert!(read != 0, "GetModuleHandleExW finds the module holding spore's own code");
        module == unsafe { GetModuleHandleW(std::ptr::null()) }
    }
}

fn installed_spore() -> Result<PathBuf, String> {
    let own = own_executable()?;
    if own.file_stem().and_then(|name| name.to_str()) == Some("spore") {
        return Ok(own);
    }
    let beside = own.parent().map(|dir| dir.join("spore")).filter(|path| path.is_file());
    let on_path = || {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|dir| dir.join("spore")).find(|candidate| candidate.is_file())
    };
    beside.or_else(on_path).ok_or_else(|| "spore is not installed".to_string())
}

impl Call {
    pub fn terminal() -> Result<Call, String> {
        let here = std::env::current_dir().map_err(|e| format!("spore could not read its working directory: {e}"))?;
        Ok(Call { here, words: Words::Terminal, spore: answering_spore()?, unset: Vec::new(), added: Vec::new() })
    }

    pub fn kept(here: &Path, unset: &[&str]) -> Result<Call, String> {
        let words = Words::Kept(Arc::new(Mutex::new(Vec::new())));
        let unset = unset.iter().map(|name| name.to_string()).collect();
        Ok(Call { here: here.to_path_buf(), words, spore: answering_spore()?, unset, added: Vec::new() })
    }

    pub fn said(&self) -> String {
        match &self.words {
            Words::Terminal => String::new(),
            Words::Kept(kept) => {
                let bytes = std::mem::take(&mut *kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    }

    pub fn say(&self, text: &str) {
        match &self.words {
            Words::Terminal => eprint!("{text}"),
            Words::Kept(kept) => keep(kept, text.as_bytes()),
        }
    }

    pub fn line(&self, line: &str) {
        self.say(&format!("{line}\n"));
    }

    pub fn print(&self, text: &str) {
        match &self.words {
            Words::Terminal => print!("{text}"),
            Words::Kept(kept) => keep(kept, text.as_bytes()),
        }
    }

    pub fn shell(&self) -> Shell {
        match &self.words {
            Words::Terminal => Shell::new(),
            Words::Kept(kept) => Shell::from_write(Box::new(Keeper(kept.clone()))),
        }
    }

    pub fn color(&self) -> bool {
        matches!(self.words, Words::Terminal) && crate::style::wants_colour()
    }

    pub fn style(&self) -> Style {
        Style::new(self.color())
    }

    pub fn var(&self, name: &str) -> Option<OsString> {
        match self.unset.iter().any(|unset| unset == name) {
            true => None,
            false => std::env::var_os(name),
        }
    }

    pub fn vars(&self) -> Vec<(String, String)> {
        std::env::vars().filter(|(name, _)| !self.unset.contains(name)).collect()
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        for name in &self.unset {
            command.env_remove(name);
        }
        command.envs(self.added.iter().map(|(name, value)| (name, value)));
        command
    }

    pub fn shown(&self, command: &mut Command) -> std::io::Result<ExitStatus> {
        match &self.words {
            Words::Terminal => command.status(),
            Words::Kept(kept) => {
                let out = command.stdin(Stdio::null()).output()?;
                keep(kept, &out.stdout);
                keep(kept, &out.stderr);
                Ok(out.status)
            }
        }
    }

    pub fn captured(&self, command: &mut Command) -> std::io::Result<Output> {
        match &self.words {
            Words::Terminal => command.stderr(Stdio::inherit()).output(),
            Words::Kept(kept) => {
                let out = command.output()?;
                keep(kept, &out.stderr);
                Ok(out)
            }
        }
    }
}

fn keep(kept: &Mutex<Vec<u8>>, bytes: &[u8]) {
    kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend_from_slice(bytes);
}

struct Keeper(Arc<Mutex<Vec<u8>>>);

impl Write for Keeper {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        keep(&self.0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

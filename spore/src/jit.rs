use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::place::{self, Image, Library};
use crate::session::Session;

const TOOLCHAIN: &str = "[toolchain]\nchannel = \"nightly\"\n";

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Patched,
    Rebuilt { because: String },
}

struct Loaded {
    handle: usize,
    image: Image,
}

pub struct Jit {
    name: String,
    folder: PathBuf,
    source: PathBuf,
    session: Session,
    library: Library,
    loaded: Loaded,
    _lock: File,
}

fn failed(path: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

fn written_if_changed(path: &Path, text: &str) -> Result<(), String> {
    match std::fs::read_to_string(path) {
        Ok(current) if current == text => Ok(()),
        _ => std::fs::write(path, text).map_err(failed(path)),
    }
}

fn manifest(name: &str, dependencies: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n{dependencies}\n[workspace]\n")
}

fn is_crate_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn claimed(prefix: &str) -> Result<(String, PathBuf, File), String> {
    let jits = crate::built::home()?.join("jit");
    for slot in 0.. {
        let name = format!("{prefix}_{slot}");
        let folder = jits.join(&name);
        std::fs::create_dir_all(folder.join("src")).map_err(failed(&folder))?;
        let path = folder.join("lock");
        let lock = File::options().create(true).truncate(false).write(true).open(&path).map_err(failed(&path))?;
        match lock.try_lock() {
            Ok(()) => return Ok((name, folder, lock)),
            Err(TryLockError::WouldBlock) => continue,
            Err(TryLockError::Error(e)) => return Err(failed(&path)(e)),
        }
    }
    unreachable!("the slots never run out")
}

fn loaded(session: &Session, source: &Path, folder: &Path) -> Result<Loaded, String> {
    static LOADS: AtomicUsize = AtomicUsize::new(0);
    let built = session.cdylib(source)?;
    let copies = folder.join("loaded");
    std::fs::create_dir_all(&copies).map_err(failed(&copies))?;
    let copy = copies.join(format!("{}.dylib", LOADS.fetch_add(1, Ordering::Relaxed)));
    std::fs::copy(&built, &copy).map_err(failed(&built))?;
    let handle = crate::opened(&copy)?;
    Ok(Loaded { handle, image: Image::loaded_from(&copy)? })
}

impl Jit {
    pub fn open(prefix: &str, dependencies: &str, source: &str) -> Result<Jit, String> {
        if !is_crate_name(prefix) {
            return Err(format!("{prefix:?} cannot name a JIT crate: a name takes lowercase letters, digits and underscores, and does not start with a digit"));
        }
        let (name, folder, lock) = claimed(prefix)?;
        let src = folder.join("src");
        let copies = folder.join("loaded");
        if copies.exists() {
            std::fs::remove_dir_all(&copies).map_err(failed(&copies))?;
        }
        written_if_changed(&folder.join("Cargo.toml"), &manifest(&name, dependencies))?;
        written_if_changed(&folder.join("rust-toolchain.toml"), TOOLCHAIN)?;
        let source_path = src.join("lib.rs");
        written_if_changed(&source_path, source)?;
        let session = Session::open(&folder.join("Cargo.toml"), Some(&folder.join("target")))?;
        let library = session.library(&source_path)?;
        let loaded = loaded(&session, &source_path, &folder)?;
        Ok(Jit { name, folder, source: source_path, session, library, loaded, _lock: lock })
    }

    pub fn update(&mut self, source: &str, changed: &[String]) -> Result<Update, String> {
        let places = changed.iter().map(|path| crate::source::function_range(source, path)).collect::<Result<Vec<_>, _>>();
        let places = match places {
            Ok(places) => places,
            Err(because) => {
                self.rebuilt(source)?;
                written_if_changed(&self.source, source)?;
                return Ok(Update::Rebuilt { because });
            }
        };
        let compiled = self.session.patch(&self.source, source.to_owned(), &places)?;
        if !compiled.succeeded {
            return Err(compiled.failed(format!("the JIT crate {} did not compile", self.name)));
        }
        let placed = match compiled.missing.is_empty() {
            true => self.placed(&compiled.objects),
            false => Err(format!("{} is not in the loaded library", compiled.missing.join(", "))),
        };
        for object in &compiled.objects {
            std::fs::remove_file(object).map_err(failed(object))?;
        }
        let update = match placed {
            Ok(()) => Update::Patched,
            Err(because) => {
                self.rebuilt(source)?;
                Update::Rebuilt { because }
            }
        };
        written_if_changed(&self.source, source)?;
        Ok(update)
    }

    pub fn function(&self, name: &str) -> Result<usize, String> {
        crate::symbol(self.loaded.handle, name).ok_or_else(|| format!("the JIT crate {} has no function {name}", self.name))
    }

    fn placed(&self, objects: &[PathBuf]) -> Result<(), String> {
        let mut added = Vec::new();
        for object in objects {
            let bytes = std::fs::read(object).map_err(failed(object))?;
            added.extend(place::place(&bytes, &self.loaded.image, &self.library)?.added);
        }
        match added.is_empty() {
            true => Ok(()),
            false => Err(format!("the edit adds {}", added.join(", "))),
        }
    }

    fn rebuilt(&mut self, source: &str) -> Result<(), String> {
        let compiled = self.session.compile(&self.source, source.to_owned())?;
        if !compiled.succeeded {
            return Err(compiled.failed(format!("the JIT crate {} did not compile", self.name)));
        }
        self.loaded = loaded(&self.session, &self.source, &self.folder)?;
        Ok(())
    }
}

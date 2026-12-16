use std::collections::HashSet;
use std::hash::{DefaultHasher, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::call::Call;
use crate::workspace::{self, Compiler, Scope, Settings, Task};
use crate::{fresh, read, toolchain};

const CARRIED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/backend.tar.gz"));

pub fn home(spore_home: &Path) -> PathBuf {
    spore_home.join("backend")
}

pub fn provide(call: &Call, spore_home: &Path) -> Result<String, String> {
    let home = home(spore_home);
    let _lock = read::locked(&home, call)?;
    let source = home.join("source");
    written(CARRIED, &source)?;
    let fork = source.join("vendor").join("rustc_codegen_cranelift");
    let dir = home.join("build");
    let built = dir.join("release").join(file_name());
    let libraries = toolchain::libraries(call)?;
    let compiler = Compiler { rustc: toolchain::rustc(call)?, rustflags: rustflags(&libraries), libraries, sysroot: None };
    let settings = Settings {
        profile: "release",
        locked: false,
        offline: false,
        quiet: false,
        announced: Some("Building its code generator"),
        target_dir: Some(dir.clone()),
        call: call.clone(),
    };
    workspace::build(Task::Build, &Scope::Directory(fork), &compiler, &settings)
        .map_err(|why| format!("spore could not build its code generator: {why}"))?;
    let staged = staged(&dir, &built)?;
    crate::sysroot::hold(&staged)?;
    staged.into_os_string().into_string().map_err(|path| format!("{} is not UTF-8", Path::new(&path).display()))
}

const RESOLVED: &str = "Cargo.lock";

pub fn written(archive: &[u8], root: &Path) -> Result<(), String> {
    let unreadable = |e: std::io::Error| format!("spore could not read the code generator it carries: {e}");
    let mut entries = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let mut carried = HashSet::new();
    for entry in entries.entries().map_err(unreadable)? {
        let mut entry = entry.map_err(unreadable)?;
        let name = entry.path().map_err(unreadable)?.into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(unreadable)?;
        let path = root.join(&name);
        if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        carried.insert(path);
    }
    for file in fresh::files_under(root) {
        if !carried.contains(&file) && file.file_name() != Some(RESOLVED.as_ref()) {
            std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        }
    }
    Ok(())
}

pub fn staged(dir: &Path, built: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(built).map_err(|e| format!("{}: {e}", built.display()))?;
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    let name = built.file_name().ok_or_else(|| format!("{} names no file", built.display()))?;
    let home = dir.join("clif").join(format!("{:016x}", hasher.finish()));
    let staged = home.join(name);
    if staged.is_file() {
        return Ok(staged);
    }
    std::fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
    let partial = home.join(format!("{}.partial", name.to_string_lossy()));
    std::fs::write(&partial, &bytes).map_err(|e| format!("{}: {e}", partial.display()))?;
    std::fs::rename(&partial, &staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    Ok(staged)
}

fn file_name() -> String {
    format!("{}rustc_codegen_cranelift{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX)
}

fn rustflags(libraries: &Path) -> Vec<String> {
    let native = format!("native={}", libraries.display());
    ["-L", native.as_str(), "-Zallow-features=rustc_private,f16,f128", "--cap-lints", "allow"].map(str::to_string).to_vec()
}

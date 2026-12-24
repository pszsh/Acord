#[cfg(not(windows))]
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub enum Made {
    Data,
    Program,
}

pub fn replace(path: &Path, bytes: &[u8], made: Made) -> Result<(), String> {
    let name = path.file_name().ok_or_else(|| format!("{} names no file", path.display()))?.to_string_lossy();
    let staged = path.with_file_name(format!(".{name}.{}", std::process::id()));
    fs::write(&staged, bytes).map_err(|why| format!("{}: {why}", staged.display()))?;
    if let Made::Program = made {
        runnable(&staged)?;
    }
    fs::rename(&staged, path).map_err(|why| format!("{}: {why}", path.display()))
}

#[cfg(unix)]
fn runnable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|why| format!("{}: {why}", path.display()))
}

#[cfg(not(unix))]
fn runnable(_path: &Path) -> Result<(), String> {
    Ok(())
}

pub fn spore_toolchain() -> Result<PathBuf, String> {
    let spore = match std::env::var_os("SPORE_HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home),
        _ => std::env::home_dir().ok_or("there is no home folder for ~/.spore")?.join(".spore"),
    };
    Ok(spore.join("toolchain"))
}

pub fn made(dir: PathBuf) -> Result<PathBuf, String> {
    fs::create_dir_all(&dir).map_err(|why| format!("{}: {why}", dir.display()))?;
    Ok(dir)
}

#[cfg(not(windows))]
pub fn home() -> Result<PathBuf, String> {
    env::var_os("HOME").map(PathBuf::from).ok_or_else(|| "HOME is not set".to_string())
}

#[cfg(not(windows))]
fn xdg(var: &str, default: &str) -> Result<PathBuf, String> {
    match env::var_os(var) {
        Some(dir) if !dir.is_empty() => Ok(PathBuf::from(dir)),
        _ => Ok(home()?.join(default)),
    }
}

#[cfg(not(windows))]
pub fn data_home() -> Result<PathBuf, String> {
    xdg("XDG_DATA_HOME", ".local/share")
}

#[cfg(not(windows))]
pub fn config_home() -> Result<PathBuf, String> {
    xdg("XDG_CONFIG_HOME", ".config")
}

#[cfg(not(windows))]
pub fn bin_home() -> Result<PathBuf, String> {
    xdg("XDG_BIN_HOME", ".local/bin")
}

#[cfg(unix)]
pub fn replaced(program: bool) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let folder = env::temp_dir().join(format!("acord-replaced-{}-{program}", std::process::id()));
    made(folder.clone())?;
    let path = folder.join("tool");
    fs::write(&path, "old").map_err(|why| format!("{}: {why}", path.display()))?;
    let made = match program {
        true => Made::Program,
        false => Made::Data,
    };
    replace(&path, b"new", made)?;
    let mode = fs::metadata(&path).map_err(|why| format!("{}: {why}", path.display()))?.permissions().mode() & 0o777;
    let text = fs::read_to_string(&path).map_err(|why| format!("{}: {why}", path.display()))?;
    let files = fs::read_dir(&folder).map_err(|why| format!("{}: {why}", folder.display()))?.count();
    fs::remove_dir_all(&folder).map_err(|why| format!("{}: {why}", folder.display()))?;
    Ok(format!("{mode:o} {text} {files}"))
}

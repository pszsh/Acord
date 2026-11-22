#[cfg(not(windows))]
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
        Err(why) => return Err(format!("{}: {why}", path.display())),
    }
    fs::write(path, bytes).map_err(|why| format!("{}: {why}", path.display()))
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

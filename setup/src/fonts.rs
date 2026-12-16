#[cfg(windows)]
use std::env;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "macos"))]
use std::process::Command;

use crate::places;

pub fn install(faces: &[(String, Vec<u8>)]) -> Result<(), String> {
    let dir = places::made(system_font_dir()?)?;
    let mut written = Vec::new();
    for (file, sfnt) in faces {
        let path = dir.join(format!("{file}.ttf"));
        places::replace(&path, sfnt, places::Made::Data)?;
        written.push((file.as_str(), path));
    }
    register(&dir, &written)?;
    eprintln!("Installed {} fonts in {}", written.len(), dir.display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn system_font_dir() -> Result<PathBuf, String> {
    Ok(places::home()?.join("Library/Fonts"))
}

#[cfg(target_os = "linux")]
fn system_font_dir() -> Result<PathBuf, String> {
    Ok(places::data_home()?.join("fonts/Acord"))
}

#[cfg(windows)]
fn system_font_dir() -> Result<PathBuf, String> {
    let local = env::var_os("LOCALAPPDATA").ok_or_else(|| "LOCALAPPDATA is not set".to_string())?;
    Ok(PathBuf::from(local).join("Microsoft/Windows/Fonts"))
}

#[cfg(target_os = "macos")]
fn register(_dir: &Path, _written: &[(&str, PathBuf)]) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn register(dir: &Path, _written: &[(&str, PathBuf)]) -> Result<(), String> {
    let status = Command::new("fc-cache").arg("-f").arg(dir).status();
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err("fc-cache could not index the fonts".to_string()),
        Err(why) => Err(format!("failed to run fc-cache: {why}")),
    }
}

#[cfg(windows)]
fn register(_dir: &Path, written: &[(&str, PathBuf)]) -> Result<(), String> {
    for (file, path) in written {
        let status = Command::new("reg")
            .args(["add", r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts", "/v"])
            .arg(format!("{file} (TrueType)"))
            .args(["/t", "REG_SZ", "/d"])
            .arg(path)
            .arg("/f")
            .status();
        match status {
            Ok(status) if status.success() => {}
            Ok(_) => return Err(format!("{file} could not be registered")),
            Err(why) => return Err(format!("failed to run reg: {why}")),
        }
    }
    Ok(())
}

use std::env;
use std::fs;
use std::path::Path;

const SYSTEM_FONTS: &str = "ACORD_INSTALL_SYSTEM_FONTS";

pub fn wanted() -> Result<bool, String> {
    match env::var(SYSTEM_FONTS).ok().as_deref() {
        None | Some("1") | Some("true") => Ok(true),
        Some("0") | Some("false") => Ok(false),
        Some(other) => Err(format!("{SYSTEM_FONTS} is `{other}`; it takes true or false")),
    }
}

pub fn install(repo_root: &Path) -> Result<(), String> {
    let licence_path = repo_root.join("LICENCE");
    let licence = fs::read_to_string(&licence_path).map_err(|why| format!("{}: {why}", licence_path.display()))?;
    let faces: Vec<(String, Vec<u8>)> = foundry::drawn(&licence).into_iter().map(|(file, font)| (file.to_string(), awoff2::sfnt::write(&font))).collect();
    acord_setup::fonts::install(&faces)
}

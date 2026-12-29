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
    let folder = env::temp_dir().join("acord-fonts");
    let _ = fs::remove_dir_all(&folder);
    let shown = |path: &Path, why: std::io::Error| format!("{}: {why}", path.display());
    let args = ["run", "--release", "-p", "foundry", "--"].map(String::from).into_iter();
    let args: Vec<String> = args.chain([folder.display().to_string(), "LICENCE".to_string()]).collect();
    let drawn = crate::cargo(repo_root, &args).status().map_err(|why| format!("foundry did not start: {why}"))?;
    if !drawn.success() {
        return Err(format!("foundry failed: {drawn}"));
    }
    let mut faces = Vec::new();
    for entry in fs::read_dir(&folder).map_err(|why| shown(&folder, why))?.flatten() {
        let (path, bytes) = (entry.path(), fs::read(entry.path()).map_err(|why| shown(&entry.path(), why))?);
        let file = path.file_stem().and_then(|stem| stem.to_str()).ok_or_else(|| format!("{} has no name", path.display()))?;
        faces.push((file.to_string(), bytes));
    }
    faces.sort();
    acord_setup::fonts::install(&faces)
}

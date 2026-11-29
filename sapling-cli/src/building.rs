use std::path::{Path, PathBuf};

pub const DECLARED: &str = "build";
const DECLARED_START: [&str; 2] = ["spore", "build"];

pub fn declared(stage: &Path) -> Result<Vec<String>, String> {
    let said = std::fs::read_to_string(stage.join(DECLARED)).map(|t| t.trim().to_string()).unwrap_or_default();
    if said.is_empty() {
        return Ok(Vec::new());
    }
    let words: Vec<String> = said.split_whitespace().map(str::to_string).collect();
    match words.starts_with(&DECLARED_START.map(str::to_string)) {
        true => Ok(words[DECLARED_START.len()..].to_vec()),
        false => Err(format!("`.sapling/{DECLARED}` holds a `spore build` command, and it says `{said}`")),
    }
}

pub struct Built {
    pub units: Vec<PathBuf>,
    pub native: Native,
}

#[derive(Default, Hash)]
pub struct Native {
    pub searched: Vec<String>,
    pub linked: Vec<String>,
}

pub fn library(declared: &[String], at: &Path, into: &Path, package: &str, carried: Option<&crate::prepare::Carried>) -> Result<Built, String> {
    let spore = spore_cli::call::installed_spore()?;
    let mut building = std::process::Command::new(&spore);
    building
        .current_dir(at)
        .arg("build")
        .args(declared)
        .args(["--units", package])
        .env("CARGO_TARGET_DIR", into)
        .env_remove("CARGO_BUILD_TARGET_DIR");
    if let Some(carried) = carried {
        carried.onto(&mut building);
    }
    let built = building.output().map_err(|e| format!("{} would not start: {e}", spore.display()))?;
    if !built.status.success() {
        return Err(format!("{}{}", String::from_utf8_lossy(&built.stderr), String::from_utf8_lossy(&built.stdout)).trim_end().to_string());
    }
    let mut units = Vec::new();
    let mut native = Native::default();
    for line in String::from_utf8_lossy(&built.stdout).lines().filter(|line| !line.is_empty()) {
        match line.split_once(' ') {
            Some((spore_cli::SEARCHED, searched)) => native.searched.push(searched.to_string()),
            Some((spore_cli::LINKED, linked)) => native.linked.push(linked.to_string()),
            _ if line.ends_with(clif_module::NATIVE_EXTENSION) => {
                let named = std::fs::read_to_string(line).map_err(|e| format!("{line}: {e}"))?;
                native.linked.extend(named.lines().filter_map(|named| named.split_once(' ')).map(|(kind, name)| format!("{kind}={name}")));
            }
            _ => units.push(PathBuf::from(line)),
        }
    }
    match units.is_empty() {
        true => Err(format!("spore built `{package}` and kept none of its compiled units")),
        false => Ok(Built { units, native }),
    }
}

pub fn sysroot() -> Result<PathBuf, String> {
    let spore = spore_cli::call::installed_spore()?;
    let asked = std::process::Command::new(&spore).arg("code-generator").output().map_err(|e| format!("{} would not start: {e}", spore.display()))?;
    let said = String::from_utf8_lossy(&asked.stdout).into_owned();
    match (asked.status.success(), said.lines().nth(1)) {
        (true, Some(sysroot)) => Ok(PathBuf::from(sysroot)),
        _ => Err(format!("{} gave no code generator: {}", spore.display(), String::from_utf8_lossy(&asked.stderr).trim_end())),
    }
}

pub fn for_this_code_generator(built: &Path, sysroot: &Path) -> Result<PathBuf, String> {
    let named = sysroot.file_name().ok_or_else(|| format!("{} names no code generator", sysroot.display()))?;
    std::fs::create_dir_all(built).map_err(|e| format!("{}: {e}", built.display()))?;
    for entry in std::fs::read_dir(built).map_err(|e| format!("{}: {e}", built.display()))?.flatten() {
        if entry.file_name() != named && entry.path().is_dir() {
            std::fs::remove_dir_all(entry.path()).map_err(|e| format!("{}: {e}", entry.path().display()))?;
        }
    }
    Ok(built.join(named))
}

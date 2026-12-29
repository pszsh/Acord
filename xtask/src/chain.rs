use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sha2::{Digest, Sha256};

/// a file attached to a release, and the hash of what it holds
pub struct Published {
    pub name: &'static str,
    pub sha256: &'static str,
}

/// the spore and Cordial published for one platform
pub struct Binaries {
    pub os: &'static str,
    pub arch: &'static str,
    pub spore: Published,
    pub cordial: Published,
}

/// a release whose spore builds a later one
pub struct Place {
    pub tag: &'static str,
    pub commit: &'static str,
    pub binaries: &'static [Binaries],
}

/// the release whose spore builds this one's spore and Cordial, or none when cargo builds them
pub const BUILT_BY: Option<Place> = None;

const HOST: &str = "https://git.else-if.org/jess";
const EARLIER: &str = "/tmp/acord/bootstrap";

fn failed(why: String) -> ExitCode {
    eprintln!("{why}");
    ExitCode::from(1)
}

fn in_folder(what: &str, folder: &Path, args: &[&str]) -> Result<(), ExitCode> {
    eprintln!("→ {what} {} (in {})", args.join(" "), folder.display());
    crate::outcome(Command::new(what).args(args).current_dir(folder).status(), what)
}

fn told(folder: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git").args(args).current_dir(folder).output().map_err(|why| format!("git: {why}"))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_string()),
        false => Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim())),
    }
}

fn emptied(folder: &Path) -> Result<(), ExitCode> {
    if folder.exists() {
        std::fs::remove_dir_all(folder).map_err(|why| failed(format!("{}: {why}", folder.display())))?;
    }
    std::fs::create_dir_all(folder).map_err(|why| failed(format!("{}: {why}", folder.display())))
}

/// what bootstrap does with a submodule, given git's status line for it
pub fn fetches(status: &str, is_ahead: bool, is_edited: bool) -> Result<bool, String> {
    match (status.chars().next(), is_ahead, is_edited) {
        (Some('-'), _, _) | (Some('+'), false, false) => Ok(true),
        (Some('+'), false, true) => Err("has changes in it and is on another commit than this clone asks for. Commit or undo them, then run it again".to_string()),
        _ => Ok(false),
    }
}

/// brings the submodules to the commits this clone names, leaving anyone's own work where it is
pub fn submodules_ready(repo_root: &Path) -> Result<(), ExitCode> {
    let listed = told(repo_root, &["submodule", "status"]).map_err(|why| failed(format!("{why}\nthis needs a git clone of {HOST}/Acord, not a downloaded copy of its files")))?;
    for status in listed.lines() {
        let path = status[1..].split_whitespace().nth(1).ok_or_else(|| failed(format!("git gave an unreadable submodule status: {status}")))?;
        let folder = repo_root.join(path);
        let is_there = !status.starts_with('-');
        let staged = told(repo_root, &["ls-files", "-s", "--", path]).map_err(failed)?;
        let wanted = staged.split_whitespace().nth(1).unwrap_or_default();
        let is_ahead = is_there && told(&folder, &["merge-base", "--is-ancestor", wanted, "HEAD"]).is_ok();
        let is_edited = is_there && told(&folder, &["status", "--porcelain", "--untracked-files=no"]).is_ok_and(|edits| !edits.is_empty());
        if fetches(status, is_ahead, is_edited).map_err(|why| failed(format!("{path} {why} ({wanted}).")))? {
            in_folder("git", repo_root, &["submodule", "update", "--init", "--", path])?;
        }
    }
    Ok(())
}

pub fn hash_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// a published file, once it is what this clone expects
fn downloaded(repository: &str, tag: &str, file: &Published, folder: &Path) -> Result<PathBuf, ExitCode> {
    let url = format!("{HOST}/{repository}/releases/download/{tag}/{}", file.name);
    in_folder("curl", folder, &["-fL", "-o", file.name, &url])?;
    let path = folder.join(file.name);
    let bytes = std::fs::read(&path).map_err(|why| failed(format!("{}: {why}", path.display())))?;
    match hash_of(&bytes) == file.sha256 {
        true => Ok(path),
        false => Err(failed(format!("{url} is not the file this release was made with: its hash is {}, not {}", hash_of(&bytes), file.sha256))),
    }
}

/// the only folder an archive holds
fn unpacked(archive: &Path, folder: &Path) -> Result<PathBuf, ExitCode> {
    let into = folder.join(archive.file_name().expect("an archive has a name")).with_extension("d");
    emptied(&into)?;
    in_folder("tar", &into, &["-xf", &archive.display().to_string()])?;
    let entries = std::fs::read_dir(&into).map_err(|why| failed(format!("{}: {why}", into.display())))?;
    entries.flatten().map(|entry| entry.path()).find(|path| path.is_dir()).ok_or_else(|| failed(format!("{} holds no folder", archive.display())))
}

/// installs an earlier release's spore and Cordial: published ones, or built by its own bootstrap
pub fn installed(place: &Place) -> Result<(), ExitCode> {
    let folder = Path::new(EARLIER).join(place.tag);
    emptied(&folder)?;
    eprintln!("this release is built by {}'s spore, so that comes first", place.tag);
    let published = place.binaries.iter().find(|built| built.os == std::env::consts::OS && built.arch == std::env::consts::ARCH);
    if let Some(built) = published {
        let spore = unpacked(&downloaded("spore", place.tag, &built.spore, &folder)?, &folder)?;
        let cordial = unpacked(&downloaded("cordial", place.tag, &built.cordial, &folder)?, &folder)?;
        return crate::install_published(&spore.join("bin"), &cordial.join("toolchain")).map_err(failed);
    }
    in_folder("git", &folder, &["clone", "--depth", "1", "--branch", place.tag, &format!("{HOST}/Acord.git"), "."])?;
    let commit = told(&folder, &["rev-parse", "HEAD"]).map_err(failed)?;
    if commit != place.commit {
        return Err(failed(format!("{} is at {commit}, and this release was made with it at {}", place.tag, place.commit)));
    }
    let mut bootstrap = Command::new("cargo");
    bootstrap.args(["xtask", "bootstrap", "--toolchain=2"]).current_dir(&folder).env_remove("RUSTUP_TOOLCHAIN").env_remove("CARGO_TARGET_DIR");
    crate::outcome(bootstrap.status(), "cargo")
}

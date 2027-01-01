use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sha2::{Digest, Sha256};

/// a file, the release it is attached to, and the hash of what it holds
pub struct Published {
    pub tag: &'static str,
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
/// where 0.9.0 and its first patch build spore and Cordial, whatever folder they are cloned into
const BUILT_IN: [&str; 2] = ["/tmp/spore/target", "/tmp/cordial/build"];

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

/// how a clone stands beside the branch it follows
pub struct Clone<'a> {
    pub branch: &'a str,
    pub is_edited: bool,
    pub ahead: u32,
    pub behind: u32,
}

/// whether bootstrap moves a clone to the latest commit, or why it builds the clone as it is
pub fn catches_up(clone: &Clone) -> Result<bool, String> {
    match clone {
        Clone { branch: "HEAD", .. } => Err("This clone is on a commit of its own, not on a branch, so that commit is what gets built.".to_string()),
        Clone { behind: 0, .. } => Ok(false),
        Clone { is_edited: true, behind, .. } => Err(format!("This clone has edits in it, so it stays {} behind and is built as it is.", crate::progress::counted(u64::from(*behind), "commit"))),
        Clone { ahead: 1.., behind, .. } => Err(format!("This clone has commits of its own, so it stays {} behind and is built as it is.", crate::progress::counted(u64::from(*behind), "commit"))),
        _ => Ok(true),
    }
}

/// moves the clone to the latest commit of its branch, and says whether it moved
pub fn caught_up(repo_root: &Path) -> Result<bool, ExitCode> {
    let asked = |args: &[&str]| told(repo_root, args).map_err(failed);
    let branch = asked(&["rev-parse", "--abbrev-ref", "HEAD"])?;
    if branch != "HEAD" {
        if told(repo_root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_err() {
            eprintln!("The branch {branch} follows no other, so it is built as it is.");
            return Ok(false);
        }
        if let Err(why) = told(repo_root, &["fetch"]) {
            eprintln!("The latest commits could not be fetched, so this clone is built as it is. {why}");
            return Ok(false);
        }
    }
    let count = |range: &str| told(repo_root, &["rev-list", "--count", range]).ok().and_then(|count| count.parse().ok()).unwrap_or(0);
    let edits = asked(&["status", "--porcelain", "--untracked-files=no", "--ignore-submodules=all"])?;
    let clone = Clone { branch: &branch, is_edited: !edits.is_empty(), ahead: count("@{upstream}..HEAD"), behind: count("HEAD..@{upstream}") };
    match catches_up(&clone) {
        Ok(false) => Ok(false),
        Ok(true) => in_folder("git", repo_root, &["merge", "--ff-only", "@{upstream}"]).map(|()| true),
        Err(why) => {
            eprintln!("{why}");
            Ok(false)
        }
    }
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
pub fn submodules_ready(repo_root: &Path, unneeded: &[&str]) -> Result<(), ExitCode> {
    let listed = told(repo_root, &["submodule", "status"]).map_err(|why| failed(format!("{why}\nthis needs a git clone of {HOST}/Acord, not a downloaded copy of its files")))?;
    for status in listed.lines() {
        let path = status[1..].split_whitespace().nth(1).ok_or_else(|| failed(format!("git gave an unreadable submodule status: {status}")))?;
        if unneeded.contains(&path) {
            continue;
        }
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
fn downloaded(repository: &str, file: &Published, folder: &Path) -> Result<PathBuf, ExitCode> {
    let url = format!("{HOST}/{repository}/releases/download/{}/{}", file.tag, file.name);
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

const OWNER: &str = "built-from";
/// downloads, each named by its hash
const DOWNLOADS: &str = "cache";

/// whether what a build folder holds came from another source, whose files' dates say nothing about this one's
pub fn is_anothers(held: Option<&str>, owner: &str) -> bool {
    held != Some(owner)
}

/// a build folder holding nothing from another source
pub fn claimed(folder: &Path, owner: &str) -> Result<(), ExitCode> {
    let refused = |why: std::io::Error| failed(format!("{}: {why}", folder.display()));
    std::fs::create_dir_all(folder).map_err(refused)?;
    let held = std::fs::read_to_string(folder.join(OWNER)).ok();
    if is_anothers(held.as_deref(), owner) {
        for entry in std::fs::read_dir(folder).map_err(refused)? {
            let entry = entry.map_err(refused)?;
            if entry.file_name() == DOWNLOADS {
                continue;
            }
            let (path, kind) = (entry.path(), entry.file_type().map_err(refused)?);
            let removed = match (kind.is_symlink(), kind.is_dir()) {
                (true, _) => std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path)),
                (_, true) => std::fs::remove_dir_all(&path),
                _ => std::fs::remove_file(&path),
            };
            removed.map_err(refused)?;
        }
    }
    std::fs::write(folder.join(OWNER), owner).map_err(refused)
}

pub fn built_for<'a>(binaries: &'a [Binaries], os: &str, arch: &str) -> Option<&'a Binaries> {
    binaries.iter().find(|built| built.os == os && built.arch == arch)
}

fn fetched(built: &Binaries, folder: &Path) -> Result<(), ExitCode> {
    let spore = unpacked(&downloaded("spore", &built.spore, folder)?, folder)?;
    let cordial = unpacked(&downloaded("cordial", &built.cordial, folder)?, folder)?;
    crate::install_published(&spore.join("bin"), &cordial.join("toolchain")).map_err(failed)
}

/// installs the spore and Cordial published for this platform
pub fn initialized(builds: &Path) -> Result<(), ExitCode> {
    use crate::release::BINARIES;
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let Some(built) = built_for(BINARIES, os, arch) else {
        return Err(failed(format!("There is no Spore for {os} {arch} yet. `cargo xtask bootstrap` builds one.")));
    };
    let folder = builds.join("spore-init");
    emptied(&folder)?;
    eprintln!("Installing Spore {} and Cordial {} for {os} {arch}", built.spore.tag, built.cordial.tag);
    fetched(built, &folder)?;
    std::fs::remove_dir_all(&folder).map_err(|why| failed(format!("{}: {why}", folder.display())))?;
    eprintln!("\nSpore and Cordial are installed. `spore install` builds Acord.");
    Ok(())
}

/// installs an earlier release's spore and Cordial: published ones, or built by its own bootstrap
pub fn installed(place: &Place, builds: &Path) -> Result<(), ExitCode> {
    let folder = builds.join("bootstrap").join(place.tag);
    emptied(&folder)?;
    eprintln!("this release is built by {}'s spore, so that comes first", place.tag);
    if let Some(built) = built_for(place.binaries, std::env::consts::OS, std::env::consts::ARCH) {
        return fetched(built, &folder);
    }
    in_folder("git", &folder, &["clone", "--depth", "1", "--branch", place.tag, &format!("{HOST}/Acord.git"), "."])?;
    let commit = told(&folder, &["rev-parse", "HEAD"]).map_err(failed)?;
    if commit != place.commit {
        return Err(failed(format!("{} is at {commit}, and this release was made with it at {}", place.tag, place.commit)));
    }
    for built in BUILT_IN {
        claimed(Path::new(built), place.tag)?;
    }
    let mut bootstrap = Command::new("cargo");
    bootstrap.args(["xtask", "bootstrap", "--toolchain=2"]).current_dir(&folder).env_remove("RUSTUP_TOOLCHAIN").env_remove("CARGO_TARGET_DIR");
    crate::outcome(bootstrap.status(), "cargo")
}

use std::path::{Path, PathBuf};

use acord_setup::record::{self, Choices, Record};
use acord_setup::tools::{self, Tool};

pub fn chosen(args: &[String]) -> Result<Choices, String> {
    let mut choices = Choices::default();
    for arg in args {
        match arg.as_str() {
            "spore" => choices.spore = true,
            "sapling" => choices.sapling = true,
            "command" => choices.command = true,
            "fonts" => choices.fonts = true,
            other => return Err(format!("`{other}` is not a setup choice; the choices are spore, sapling, command and fonts")),
        }
    }
    Ok(choices)
}

pub fn carried_out(choices: Choices) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|why| format!("Acord could not find its own executable: {why}"))?;
    let bin = tools::cargo_bin()?;
    for (tool, wanted) in [(Tool::Spore, choices.spore), (Tool::Sapling, choices.sapling)] {
        if wanted {
            tools::install(tool, &helpers(&exe), &bin)?;
        }
    }
    if choices.fonts {
        acord_setup::fonts::install(&acord_viewport::fonts::files())?;
    }
    #[cfg(not(windows))]
    if choices.command {
        acord_setup::command::install(&app_of(&exe)?)?;
    }
    record::write(&record::notes_dir()?, &Record { build: record::build_of(&exe)?, choices })
}

#[cfg(target_os = "macos")]
fn helpers(exe: &Path) -> PathBuf {
    exe.parent().and_then(Path::parent).map_or_else(PathBuf::new, |contents| contents.join("Helpers"))
}

#[cfg(not(target_os = "macos"))]
fn helpers(exe: &Path) -> PathBuf {
    exe.parent().map_or_else(PathBuf::new, Path::to_path_buf)
}

#[cfg(target_os = "macos")]
fn app_of(exe: &Path) -> Result<PathBuf, String> {
    exe.ancestors()
        .find(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} is not inside an app, so the acord command has nothing to open", exe.display()))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn app_of(exe: &Path) -> Result<PathBuf, String> {
    Ok(exe.to_path_buf())
}

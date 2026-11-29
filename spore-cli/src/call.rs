use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Mutex};

use cargo_util_terminal::Shell;

use crate::style::Style;

pub const ANSWERING: &str = "SPORE_ANSWERS";

#[derive(Clone)]
pub enum Words {
    Terminal,
    Kept(Arc<Mutex<Vec<u8>>>),
}

#[derive(Clone)]
pub enum CodeGenerator {
    Carried,
    Installed(PathBuf),
}

#[derive(Clone)]
pub struct Call {
    pub here: PathBuf,
    pub words: Words,
    pub spore: PathBuf,
    pub unset: Vec<String>,
    pub added: Vec<(String, OsString)>,
    pub code_generator: CodeGenerator,
}

pub fn own_executable() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("spore could not find its own executable: {e}"))
}

pub fn installed_spore() -> Result<PathBuf, String> {
    let own = own_executable()?;
    if own.file_stem().and_then(|name| name.to_str()) == Some("spore") {
        return Ok(own);
    }
    let beside = own.parent().map(|dir| dir.join("spore")).filter(|path| path.is_file());
    let on_path = || {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|dir| dir.join("spore")).find(|candidate| candidate.is_file())
    };
    beside.or_else(on_path).ok_or_else(|| "spore is not installed".to_string())
}

impl Call {
    pub fn terminal() -> Result<Call, String> {
        let here = std::env::current_dir().map_err(|e| format!("spore could not read its working directory: {e}"))?;
        Ok(Call { here, words: Words::Terminal, spore: own_executable()?, unset: Vec::new(), added: Vec::new(), code_generator: CodeGenerator::Carried })
    }

    pub fn kept(here: &Path, unset: &[&str]) -> Result<Call, String> {
        let words = Words::Kept(Arc::new(Mutex::new(Vec::new())));
        let unset = unset.iter().map(|name| name.to_string()).collect();
        Ok(Call { here: here.to_path_buf(), words, spore: own_executable()?, unset, added: Vec::new(), code_generator: CodeGenerator::Carried })
    }

    pub fn said(&self) -> String {
        match &self.words {
            Words::Terminal => String::new(),
            Words::Kept(kept) => {
                let bytes = std::mem::take(&mut *kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    }

    pub fn say(&self, text: &str) {
        match &self.words {
            Words::Terminal => eprint!("{text}"),
            Words::Kept(kept) => keep(kept, text.as_bytes()),
        }
    }

    pub fn line(&self, line: &str) {
        self.say(&format!("{line}\n"));
    }

    pub fn print(&self, text: &str) {
        match &self.words {
            Words::Terminal => print!("{text}"),
            Words::Kept(kept) => keep(kept, text.as_bytes()),
        }
    }

    pub fn shell(&self) -> Shell {
        match &self.words {
            Words::Terminal => Shell::new(),
            Words::Kept(kept) => Shell::from_write(Box::new(Keeper(kept.clone()))),
        }
    }

    pub fn color(&self) -> bool {
        matches!(self.words, Words::Terminal) && crate::style::wants_colour()
    }

    pub fn style(&self) -> Style {
        Style::new(self.color())
    }

    pub fn var(&self, name: &str) -> Option<OsString> {
        match self.unset.iter().any(|unset| unset == name) {
            true => None,
            false => std::env::var_os(name),
        }
    }

    pub fn vars(&self) -> Vec<(String, String)> {
        std::env::vars().filter(|(name, _)| !self.unset.contains(name)).collect()
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        for name in &self.unset {
            command.env_remove(name);
        }
        command.envs(self.added.iter().map(|(name, value)| (name, value)));
        command
    }

    pub fn shown(&self, command: &mut Command) -> std::io::Result<ExitStatus> {
        match &self.words {
            Words::Terminal => command.status(),
            Words::Kept(kept) => {
                let out = command.stdin(Stdio::null()).output()?;
                keep(kept, &out.stdout);
                keep(kept, &out.stderr);
                Ok(out.status)
            }
        }
    }

    pub fn captured(&self, command: &mut Command) -> std::io::Result<Output> {
        match &self.words {
            Words::Terminal => command.stderr(Stdio::inherit()).output(),
            Words::Kept(kept) => {
                let out = command.output()?;
                keep(kept, &out.stderr);
                Ok(out)
            }
        }
    }
}

fn keep(kept: &Mutex<Vec<u8>>, bytes: &[u8]) {
    kept.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend_from_slice(bytes);
}

struct Keeper(Arc<Mutex<Vec<u8>>>);

impl Write for Keeper {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        keep(&self.0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

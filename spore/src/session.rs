use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::baseline::{self, Call};
use crate::driver::{self, Compiled, Driver, Request};
use crate::toolchain::Toolchain;

pub enum Rebuild {
    Built,
    Refused(String),
    Cargo(String),
}

pub struct Session {
    project: PathBuf,
    target_directory: PathBuf,
    toolchain: Toolchain,
    calls: Vec<Call>,
    artifacts: BTreeMap<String, Vec<PathBuf>>,
    owners: BTreeMap<PathBuf, usize>,
    driver: Driver,
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))
}

impl Session {
    pub fn open(manifest: &Path, target: Option<&Path>) -> Result<Session, String> {
        let manifest = canonical(manifest)?;
        let project = manifest.parent().ok_or_else(|| format!("{} has no folder", manifest.display()))?;
        let toolchain = Toolchain::of(project)?;
        let binary = driver::built(&toolchain)?;
        let baseline = baseline::baseline(&manifest, &toolchain, &binary, target)?;
        let mut session = Session {
            project: project.to_path_buf(),
            target_directory: canonical(&baseline.target_directory)?,
            toolchain,
            calls: baseline.calls,
            artifacts: baseline.artifacts,
            owners: BTreeMap::new(),
            driver: Driver::start(&binary)?,
        };
        session.warm()?;
        Ok(session)
    }

    fn warm(&mut self) -> Result<(), String> {
        for (index, call) in self.calls.iter().enumerate() {
            let checked = self.driver.compile(Request::Check, call, &BTreeMap::new(), &[])?;
            if !checked.succeeded {
                return Err(checked.failed(format!("{} did not compile as cargo built it", call.crate_name())));
            }
            self.owners.extend(checked.read.into_iter().map(|path| (path, index)));
        }
        Ok(())
    }

    pub fn sources(&self) -> impl Iterator<Item = &Path> {
        self.owners.keys().map(PathBuf::as_path).filter(|path| path.starts_with(&self.project) && !path.starts_with(&self.target_directory))
    }

    fn owner(&self, path: &Path) -> Result<usize, String> {
        self.owners.get(path).copied().ok_or_else(|| format!("no crate in this session reads {}", path.display()))
    }

    fn sent(&mut self, kind: Request, path: &Path, text: String, patched: &[Range<usize>]) -> Result<Compiled, String> {
        let path = canonical(path)?;
        let owner = self.owner(&path)?;
        self.driver.compile(kind, &self.calls[owner], &BTreeMap::from([(path, text)]), patched)
    }

    pub fn check(&mut self, path: &Path, text: String) -> Result<Compiled, String> {
        self.sent(Request::Check, path, text, &[])
    }

    pub fn compile(&mut self, path: &Path, text: String) -> Result<Compiled, String> {
        self.sent(Request::Compile, path, text, &[])
    }

    fn build_order(&self, changed: &[PathBuf]) -> Result<Vec<usize>, String> {
        let mut reached: Vec<bool> = vec![false; self.calls.len()];
        for path in changed {
            reached[self.owner(path)?] = true;
        }
        let stems: Vec<String> = self.calls.iter().map(Call::output_stem).collect();
        let depends = |on: usize, of: usize| self.calls[of].depends_on(&stems[on]);
        let mut grew = true;
        while grew {
            grew = false;
            for of in 0..self.calls.len() {
                if !reached[of] && (0..self.calls.len()).any(|on| reached[on] && depends(on, of)) {
                    reached[of] = true;
                    grew = true;
                }
            }
        }
        let mut order = Vec::new();
        let mut placed = vec![false; self.calls.len()];
        while order.len() < reached.iter().filter(|reached| **reached).count() {
            let ready = (0..self.calls.len())
                .find(|of| reached[*of] && !placed[*of] && (0..self.calls.len()).all(|on| !reached[on] || placed[on] || !depends(on, *of)))
                .ok_or("the crates spore rebuilds depend on one another in a cycle")?;
            placed[ready] = true;
            order.push(ready);
        }
        Ok(order)
    }

    fn uplifted(&self, index: usize) -> Result<(), String> {
        let call = &self.calls[index];
        if !call.crate_types().any(|kind| kind == "bin") {
            return Ok(());
        }
        let folder = call.argument("--out-dir").ok_or_else(|| format!("cargo gave {} no output folder", call.crate_name()))?;
        let built = Path::new(folder).join(format!("{}{}", call.output_stem(), std::env::consts::EXE_SUFFIX));
        let program = self.program(call.crate_name())?;
        if built == program {
            return Ok(());
        }
        std::fs::remove_file(program).map_err(|e| format!("{}: {e}", program.display()))?;
        std::fs::hard_link(&built, program).map_err(|e| format!("{}: {e}", program.display()))
    }

    pub fn rebuilt(&mut self, buffers: &BTreeMap<PathBuf, String>, changed: &[PathBuf]) -> Result<Rebuild, String> {
        let order = self.build_order(changed)?;
        if let Some(macros) = order.iter().map(|index| &self.calls[*index]).find(|call| call.crate_types().any(|kind| kind == "proc-macro")) {
            return Ok(Rebuild::Cargo(format!("{} is a proc-macro crate, which rustc loads only once", macros.crate_name())));
        }
        for index in order {
            let compiled = self.driver.compile(Request::Compile, &self.calls[index], buffers, &[])?;
            if !compiled.succeeded {
                return Ok(Rebuild::Refused(compiled.failed(format!("{} does not compile", self.calls[index].crate_name()))));
            }
            self.owners.extend(compiled.read.into_iter().map(|path| (path, index)));
            self.uplifted(index)?;
        }
        Ok(Rebuild::Built)
    }

    pub fn patch(&mut self, path: &Path, text: String, places: &[Range<usize>]) -> Result<Compiled, String> {
        self.sent(Request::Patch, path, text, places)
    }

    pub fn artifact(&self, crate_name: &str, extension: &str) -> Result<&Path, String> {
        self.artifacts
            .get(&format!("{crate_name}-lib"))
            .and_then(|files| files.iter().find(|file| file.extension().is_some_and(|e| e == extension)))
            .map(PathBuf::as_path)
            .ok_or_else(|| format!("cargo built no .{extension} for {crate_name}"))
    }

    pub fn program(&self, crate_name: &str) -> Result<&Path, String> {
        self.artifacts
            .get(&format!("{}-bin", crate_name.replace('-', "_")))
            .and_then(|files| files.iter().find(|file| file.extension().is_none()))
            .map(PathBuf::as_path)
            .ok_or_else(|| format!("cargo built no program named {crate_name}"))
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn launched(&self, command: std::process::Command) -> Result<crate::agent::Running, String> {
        crate::agent::Running::launched(command, &self.toolchain)
    }

    pub fn libraries(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        let call = self.call_of(path)?;
        let target = call.argument("--target").map(str::to_owned).unwrap_or_else(|| env!("SPORE_HOST").to_owned());
        let mut found = archives_in(&self.toolchain.sysroot.join("lib").join("rustlib").join(target).join("lib"))?;
        for pair in call.args.windows(2) {
            match (pair[0].as_str(), pair[1].split_once('=')) {
                ("-L", Some(("dependency", folder))) => found.extend(archives_in(Path::new(folder))?),
                ("--extern", Some((_, path))) if path.ends_with(".rlib") => found.push(PathBuf::from(path)),
                _ => {}
            }
        }
        let unused_runtime = match call.args.iter().any(|a| a == "panic=abort" || a == "-Cpanic=abort") {
            true => "libpanic_unwind-",
            false => "libpanic_abort-",
        };
        found.retain(|path| !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(unused_runtime)));
        found.sort();
        found.dedup();
        Ok(found)
    }

    pub fn cdylib(&self, path: &Path) -> Result<PathBuf, String> {
        let call = self.call_of(path)?;
        let folder = call.argument("--out-dir").ok_or_else(|| format!("cargo gave {} no output folder", call.crate_name()))?;
        let extra = call.args.windows(2).find_map(|pair| (pair[0] == "-C").then(|| pair[1].strip_prefix("extra-filename=")).flatten()).unwrap_or("");
        Ok(Path::new(folder).join(format!("lib{}{extra}.dylib", call.crate_name())))
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn library(&self, path: &Path) -> Result<crate::place::Library, String> {
        crate::place::Library::of(&self.libraries(path)?)
    }

    pub fn call_of(&self, path: &Path) -> Result<&Call, String> {
        Ok(&self.calls[self.owner(&canonical(path)?)?])
    }
}

fn archives_in(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut archives = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", folder.display()))?.path();
        if path.extension().is_some_and(|e| e == "rlib") {
            archives.push(path);
        }
    }
    Ok(archives)
}

use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use cargo::GlobalContext;
use cargo::ops::Packages;
use cargo::util::Filesystem;
use cargo::workspace::Workspace;
use cargo::workspace::editor::manifest::DepTable;

use crate::call::Call;
use crate::command::{Invocation, Layout, Plan};
use crate::read::{self, Kind};
use crate::{jobs, units};

pub const PROFILE: &str = "spore";
pub const BENCH_PROFILE: &str = "bench";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Task {
    Build,
    Run,
    Bench,
}

#[derive(Debug, PartialEq)]
pub enum Scope {
    Here,
    Workspace,
    Directory(PathBuf),
    Package { at: PathBuf, names: Vec<String> },
}

impl Scope {
    pub fn place(&self) -> &Path {
        match self {
            Scope::Directory(dir) | Scope::Package { at: dir, .. } => dir,
            Scope::Here | Scope::Workspace => Path::new("."),
        }
    }

    pub(crate) fn packages(&self) -> Packages {
        match self {
            Scope::Package { names, .. } => Packages::Packages(names.clone()),
            Scope::Workspace => Packages::All(Vec::new()),
            Scope::Here | Scope::Directory(_) => Packages::Default,
        }
    }
}

pub struct Compiler {
    pub rustc: PathBuf,
    pub libraries: PathBuf,
    pub sysroot: Option<PathBuf>,
    pub rustflags: Vec<String>,
}

impl Compiler {
    pub fn flags(&self) -> Vec<String> {
        let mut flags = self.rustflags.clone();
        if let Some(sysroot) = &self.sysroot {
            flags.push("--sysroot".to_string());
            flags.push(sysroot.display().to_string());
        }
        flags
    }
}

pub struct Settings<'a> {
    pub profile: &'a str,
    pub locked: bool,
    pub offline: bool,
    pub quiet: bool,
    pub announced: Option<&'a str>,
    pub target_dir: Option<PathBuf>,
    pub call: Call,
}

impl Settings<'static> {
    pub fn spore(call: Call) -> Settings<'static> {
        Settings { profile: PROFILE, locked: false, offline: false, quiet: false, announced: None, target_dir: None, call }
    }
}

pub struct Asked {
    pub manifest: Option<PathBuf>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub default_features: bool,
    pub no_deps: bool,
    pub version: u32,
    pub platforms: Vec<String>,
}

#[derive(Default)]
pub struct Built {
    pub compiles: Vec<String>,
    pub binaries: Vec<PathBuf>,
    pub cdylibs: Vec<PathBuf>,
    pub ran: usize,
    pub target_dir: PathBuf,
    run: Option<Invocation>,
    benches: Vec<Invocation>,
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string is a TOML string")
}

pub(crate) fn context(place: &Path, compiler: &Compiler, settings: &Settings) -> Result<GlobalContext, String> {
    let place = settings.call.here.join(place);
    let absolute = std::path::absolute(&place).map_err(|e| format!("{}: {e}", place.display()))?;
    let cwd = cargo_util::paths::normalize_path(&absolute);
    let home = cargo::context::homedir(&cwd).ok_or("spore could not find cargo's home directory")?;
    let mut gctx = GlobalContext::new(settings.call.shell(), cwd, home);
    if !settings.call.unset.is_empty() {
        gctx.set_env(settings.call.vars().into_iter().collect());
    }
    let mut config = vec![format!("build.rustc={}", quoted(&compiler.rustc.display().to_string()))];
    if settings.profile == PROFILE {
        config.push(format!("profile.{PROFILE}.inherits=\"release\""));
    }
    let flags = compiler.flags();
    if !flags.is_empty() {
        let flags: Vec<String> = flags.iter().map(|flag| quoted(flag)).collect();
        config.push(format!("build.rustflags=[{}]", flags.join(", ")));
    }
    gctx.configure(0, settings.quiet, None, false, settings.locked, settings.offline, &settings.target_dir, &[], &config)
        .map_err(failed)?;
    Ok(gctx)
}

pub(crate) fn failed(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn manifest(scope: &Scope, gctx: &GlobalContext) -> Result<PathBuf, String> {
    match scope {
        Scope::Directory(_) => Ok(gctx.cwd().join("Cargo.toml")),
        Scope::Here | Scope::Workspace | Scope::Package { .. } => {
            cargo::util::important_paths::find_root_manifest_for_wd(gctx.cwd()).map_err(failed)
        }
    }
}

pub(crate) fn opened<'g>(scope: &Scope, gctx: &'g GlobalContext, settings: &Settings) -> Result<Workspace<'g>, String> {
    let mut ws = Workspace::new(&manifest(scope, gctx)?, gctx).map_err(failed)?;
    if settings.target_dir.is_none() {
        let reported = ws.target_dir().into_path_unlocked();
        let chosen = chosen_target_dir(ws.root(), reported.clone(), declared_target_dir(ws.root())?);
        if chosen != reported {
            ws.set_target_dir(Filesystem::new(chosen));
        }
    }
    Ok(ws)
}

pub(crate) fn kept_units(units: &units::Units, plan: &Plan, with_allocator: bool) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    let mut dirs = std::collections::BTreeSet::new();
    for (at, unit) in units.units.iter().enumerate() {
        if !plan.keeps(unit) {
            continue;
        }
        for produced in plan.produced(at).into_iter().filter(|p| p.flavor != crate::command::Flavor::Metadata) {
            let (Some(stem), Some(dir)) = (produced.path.file_stem().and_then(|stem| stem.to_str()), produced.path.parent()) else { continue };
            prefixes.push(format!("{}.", stem.strip_prefix("lib").unwrap_or(stem)));
            dirs.insert(dir.to_path_buf());
        }
    }
    dirs.iter()
        .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|e| e == clif_module::EXTENSION || e == clif_module::ASM_EXTENSION || e == clif_module::NATIVE_EXTENSION || (with_allocator && e == clif_module::ALLOCATOR_EXTENSION)))
        .filter(|path| path.file_name().is_some_and(|name| prefixes.iter().any(|prefix| name.to_string_lossy().starts_with(prefix.as_str()))))
        .collect()
}

pub fn build(task: Task, scope: &Scope, compiler: &Compiler, settings: &Settings) -> Result<Built, String> {
    let read = read::read(scope, compiler, settings, task)?;
    let units = units::units(&read, task)?;
    let jobs = crate::memory::jobs();
    let plan = Plan::new(&read, &units, compiler, &settings.call, jobs);
    let executed = jobs::execute(&plan, jobs::Report { quiet: settings.quiet, announced: settings.announced })?;
    let mut binaries = Vec::new();
    let mut cdylibs = Vec::new();
    for &root in &units.roots {
        let unit = &units.units[root];
        let kind = &read.packages[unit.package].targets[unit.target].kind;
        for produced in plan.produced(root) {
            let Some(path) = produced.uplifted else { continue };
            match (kind, produced.crate_type.as_str()) {
                (Kind::Bin, _) => binaries.push(path),
                (Kind::Lib { .. }, "cdylib") => cdylibs.push(path),
                _ => {}
            }
        }
    }
    let run = match task {
        Task::Build | Task::Bench => None,
        Task::Run => {
            let [root] = units.roots[..] else {
                return Err(format!("`spore run` runs one binary, and this build made {}", units.roots.len()));
            };
            Some(plan.program(root, &executed.outputs)?)
        }
    };
    let benches = match task {
        Task::Bench => units.roots.iter().map(|&root| plan.bench(root, &executed.outputs)).collect::<Result<_, _>>()?,
        Task::Build | Task::Run => Vec::new(),
    };
    Ok(Built {
        compiles: executed.compiles,
        binaries,
        cdylibs,
        ran: executed.ran.iter().filter(|r| **r).count(),
        target_dir: read.target_dir.clone(),
        run,
        benches,
    })
}

pub fn process(built: &Built, program_args: &[String]) -> Result<Command, String> {
    let mut process = built.run.as_ref().ok_or("this build made nothing to run")?.command();
    process.args(program_args);
    Ok(process)
}

pub fn run(built: &Built, program_args: &[String], call: &Call) -> Result<ExitStatus, String> {
    let mut process = process(built, program_args)?;
    process.envs(call.added.iter().map(|(name, value)| (name, value)));
    call.shown(&mut process).map_err(|e| format!("spore could not start {}: {e}", Path::new(process.get_program()).display()))
}

pub fn bench(built: &Built, bench_args: &[String], call: &Call) -> Result<u8, String> {
    if built.benches.is_empty() {
        return Err("`spore bench` found no benches to run".to_string());
    }
    for invocation in &built.benches {
        let mut process = invocation.command();
        process.arg("--bench").args(bench_args);
        process.envs(call.added.iter().map(|(name, value)| (name, value)));
        let program = Path::new(process.get_program()).display().to_string();
        call.line(&call.style().line("Running", &program));
        let status = call.shown(&mut process).map_err(|e| format!("spore could not start {program}: {e}"))?;
        if !status.success() {
            return Ok(status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1));
        }
    }
    Ok(0)
}

pub fn clean(scope: &Scope, compiler: &Compiler, settings: &Settings) -> Result<(), String> {
    match scope {
        Scope::Package { names, .. } => {
            let read = read::read(scope, compiler, settings, Task::Build)?;
            let layout = Layout::new(&read.target_dir, settings.profile);
            for name in names {
                let package = read
                    .packages
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| format!("spore has built no package named {name}"))?;
                cleaned(&layout, package)?;
            }
            Ok(())
        }
        Scope::Here | Scope::Workspace | Scope::Directory(_) => {
            let gctx = context(scope.place(), compiler, settings)?;
            let ws = opened(scope, &gctx, settings)?;
            let dir = ws.target_dir().into_path_unlocked().join(settings.profile);
            match dir.exists() {
                true => std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display())),
                false => Ok(()),
            }
        }
    }
}

pub struct Runnable {
    pub manifest: PathBuf,
    pub target_dir: PathBuf,
    pub program: String,
}

pub fn runnable(scope: &Scope, compiler: &Compiler, settings: &Settings) -> Result<Runnable, String> {
    let gctx = context(scope.place(), compiler, settings)?;
    let ws = opened(scope, &gctx, settings)?;
    let package = one_package(scope, &ws, "run")?;
    let bins: Vec<&str> = package.targets().iter().filter(|target| target.is_bin()).map(|target| target.name()).collect();
    let program = match (package.manifest().default_run(), &bins[..]) {
        (Some(chosen), _) => chosen,
        (None, [only]) => only,
        (None, _) => return Err(format!("`spore run` runs one binary, and {} has {}", package.name(), bins.len())),
    };
    let target_dir = settings.target_dir.clone().unwrap_or_else(|| ws.target_dir().into_path_unlocked());
    Ok(Runnable { manifest: ws.root_manifest().to_path_buf(), target_dir, program: program.to_owned() })
}

fn one_package<'w>(scope: &Scope, ws: &'w Workspace<'_>, command: &str) -> Result<&'w cargo::workspace::Package, String> {
    let packages = scope.packages().get_packages(ws).map_err(failed)?;
    match packages[..] {
        [package] => Ok(package),
        _ => Err(format!("`spore {command}` changes one package, and this workspace selects {}", packages.len())),
    }
}

fn relocked(scope: &Scope, gctx: &GlobalContext, settings: &Settings) -> Result<(), String> {
    let mut ws = opened(scope, gctx, settings)?;
    let target_dir = ws.target_dir().into_path_unlocked();
    let _lock = read::locked(&target_dir, &settings.call)?;
    ws.set_requested_lockfile_path(Some(read::lockfile(ws.root(), &target_dir)?));
    cargo::ops::resolve_ws(&ws, false).map_err(failed).map(drop)
}

pub fn add(scope: &Scope, crates: &[String], compiler: &Compiler, settings: &Settings) -> Result<(), String> {
    let gctx = context(scope.place(), compiler, settings)?;
    let ws = opened(scope, &gctx, settings)?;
    let package = one_package(scope, &ws, "add")?;
    let dependencies = crates
        .iter()
        .map(|spec| cargo::ops::cargo_add::DepOp {
            crate_spec: Some(spec.clone()),
            rename: None,
            features: None,
            default_features: None,
            optional: None,
            public: None,
            registry: None,
            path: None,
            base: None,
            git: None,
            branch: None,
            rev: None,
            tag: None,
        })
        .collect();
    let options = cargo::ops::cargo_add::AddOptions {
        gctx: &gctx,
        spec: package,
        dependencies,
        section: DepTable::new(),
        dry_run: false,
        honor_rust_version: None,
    };
    cargo::ops::cargo_add::add(&ws, &options).map_err(failed)?;
    relocked(scope, &gctx, settings)
}

pub fn remove(scope: &Scope, crates: &[String], compiler: &Compiler, settings: &Settings) -> Result<(), String> {
    let gctx = context(scope.place(), compiler, settings)?;
    let ws = opened(scope, &gctx, settings)?;
    let package = one_package(scope, &ws, "remove")?;
    let options = cargo::ops::cargo_remove::RemoveOptions {
        gctx: &gctx,
        spec: package,
        dependencies: crates.to_vec(),
        section: DepTable::new(),
        dry_run: false,
    };
    cargo::ops::cargo_remove::remove(&options).map_err(failed)?;
    relocked(scope, &gctx, settings)
}

fn cleaned(layout: &Layout, package: &read::Package) -> Result<(), String> {
    let mut prefixes = vec![(layout.build.clone(), format!("{}-", package.name)), (layout.fingerprints.clone(), format!("{}-", package.name))];
    for target in &package.targets {
        prefixes.push((layout.deps.clone(), format!("{}-", target.crate_name)));
        prefixes.push((layout.deps.clone(), format!("lib{}-", target.crate_name)));
    }
    for (dir, prefix) in prefixes {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if !entry.file_name().to_string_lossy().starts_with(&prefix) {
                continue;
            }
            let path = entry.path();
            let removed = match path.is_dir() {
                true => std::fs::remove_dir_all(&path),
                false => std::fs::remove_file(&path),
            };
            removed.map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

pub fn metadata(asked: &Asked, compiler: &Compiler, settings: &Settings) -> Result<String, String> {
    let scope = match &asked.manifest {
        Some(manifest) => Scope::Directory(manifest.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf)),
        None => Scope::Here,
    };
    let gctx = context(scope.place(), compiler, settings)?;
    let ws = opened(&scope, &gctx, settings)?;
    let options = cargo::ops::OutputMetadataOptions {
        cli_features: cargo::resolver::CliFeatures::from_command_line(
            &asked.features,
            asked.all_features,
            asked.default_features,
        )
        .map_err(failed)?,
        no_deps: asked.no_deps,
        version: asked.version,
        filter_platforms: asked.platforms.clone(),
    };
    let info = cargo::ops::output_metadata(&ws, &options).map_err(failed)?;
    serde_json::to_string(&info).map_err(|e| format!("spore could not write the metadata: {e}"))
}

pub fn located(compiler: &Compiler, settings: &Settings) -> Result<(PathBuf, PathBuf), String> {
    let gctx = context(Path::new("."), compiler, settings)?;
    let ws = opened(&Scope::Here, &gctx, settings)?;
    Ok((ws.root().to_path_buf(), ws.target_dir().into_path_unlocked()))
}

pub fn chosen_target_dir(root: &Path, reported: PathBuf, declared: Option<PathBuf>) -> PathBuf {
    match declared {
        Some(declared) if reported == root.join("target") => declared,
        _ => reported,
    }
}

pub fn declared_target_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    let mut declared: Option<(PathBuf, PathBuf)> = None;
    for (script, assigned) in assignments(root)? {
        let dir = evaluated(root, &assigned)?;
        match &declared {
            Some((first, seen)) if *seen != dir => {
                return Err(format!(
                    "{} sets CARGO_TARGET_DIR to {} and {} sets it to {}",
                    first.display(),
                    seen.display(),
                    script.display(),
                    dir.display()
                ));
            }
            Some(_) => {}
            None => declared = Some((script, dir)),
        }
    }
    Ok(declared.map(|(_, dir)| dir))
}

fn assignments(root: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let mut found = Vec::new();
    for script in shell_scripts(root)? {
        let text = std::fs::read_to_string(&script).map_err(|e| format!("{}: {e}", script.display()))?;
        for line in text.lines() {
            let line = line.trim_start();
            let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
            if let Some(assigned) = line.strip_prefix("CARGO_TARGET_DIR=") {
                found.push((script.clone(), assigned.to_string()));
            }
        }
    }
    Ok(found)
}

fn shell_scripts(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut scripts = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(path),
                Ok(kind) if kind.is_file() && name.ends_with(".sh") => scripts.push(path),
                _ => {}
            }
        }
    }
    scripts.sort();
    Ok(scripts)
}

fn evaluated(root: &Path, assigned: &str) -> Result<PathBuf, String> {
    let out = Command::new("bash")
        .args(["-c", "eval \"value=$1\" && printf %s \"$value\"", "spore", assigned])
        .current_dir(root)
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .map_err(|e| format!("spore could not start bash: {e}"))?;
    let value = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() || value.is_empty() {
        return Err(format!("CARGO_TARGET_DIR={assigned} does not evaluate to a directory"));
    }
    Ok(root.join(value))
}

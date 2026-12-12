use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use acord_compile::run_cord;
use acord_core::eval::DocumentResult;
use acord_core::interp::Interpreter;

pub mod aliases;
pub mod as_cargo;
pub mod backend;
pub mod call;
pub mod command;
pub mod fresh;
pub mod help;
pub mod jobs;
pub mod learn;
pub mod memory;
pub mod read;
pub mod script;
pub mod style;
pub mod sysroot;
pub mod templates;
pub mod toolchain;
pub mod units;
pub mod workspace;

use call::Call;
use workspace::{Compiler, Scope, Settings, Task};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq)]
pub struct Printed {
    pub out: String,
    pub err: String,
}

#[derive(Debug, PartialEq)]
pub enum Input {
    Cord(PathBuf),
    Scope(Scope),
}

#[derive(Debug, PartialEq)]
pub struct Called {
    pub succeeded: bool,
    pub said: String,
}

#[used]
#[cfg_attr(target_vendor = "apple", unsafe(link_section = "__DATA,__mod_init_func,mod_init_funcs"))]
#[cfg_attr(any(target_os = "linux", target_os = "android", target_os = "freebsd"), unsafe(link_section = ".init_array"))]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
static ANSWER_AT_START: extern "C" fn() = answer_at_start;

extern "C" fn answer_at_start() {
    if std::env::var_os(call::ANSWERING).is_none() {
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let status = status(&args);
    std::io::Write::flush(&mut std::io::stdout()).ok();
    std::process::exit(status.into());
}

pub fn status(args: &[String]) -> u8 {
    match Call::terminal() {
        Ok(call) if as_cargo::invoked() => as_cargo::dispatched(args, &call).unwrap_or_else(|why| {
            call.line(&why);
            1
        }),
        Ok(call) => dispatched(args, &call),
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

pub fn called(here: &Path, args: &[String], unset: &[&str]) -> Called {
    let call = match Call::kept(here, unset) {
        Ok(call) => call,
        Err(why) => return Called { succeeded: false, said: why },
    };
    let status = dispatched(args, &call);
    Called { succeeded: status == 0, said: call.said() }
}

fn dispatched(args: &[String], call: &Call) -> u8 {
    dispatch(args, call, None, &mut Vec::new()).unwrap_or_else(|why| {
        call.line(&why);
        1
    })
}

fn dispatch(args: &[String], call: &Call, base: Option<&Path>, expanding: &mut Vec<String>) -> Result<u8, String> {
    if args.first().is_some_and(|first| first == "--help" || first == "-h") {
        return help::show(None, false, None, call);
    }
    match args.first().map(String::as_str) {
        Some("run") => run_command(&args[1..], call, base),
        Some("build") => build_command(&args[1..], call, base),
        Some("check") => check_command(&args[1..], call, base),
        Some("clean") => clean_command(&args[1..], call),
        Some("add") => changed("add", &args[1..], workspace::add, call),
        Some("remove") => changed("remove", &args[1..], workspace::remove, call),
        Some("metadata") => metadata_command(&args[1..], call),
        Some("learn") => learn::learn_command(&args[1..], call),
        Some("help") => help_command(&args[1..], call),
        Some("info") => help::show(None, true, args.first().map(String::as_str), call),
        Some(CODE_GENERATOR) => code_generator_command(call),
        Some(other) => workspace_command(other, &args[1..], call, expanding),
        None => Err("spore needs a command, such as `run` or `build`".to_string()),
    }
}

pub fn input(word: Option<&str>, here: &Path) -> Input {
    let Some(word) = word else { return Input::Scope(Scope::Here) };
    let path = Path::new(word);
    let located = here.join(path);
    if located.is_dir() {
        Input::Scope(Scope::Directory(path.to_path_buf()))
    } else if located.is_file() || word.chars().any(|c| c == '.' || std::path::is_separator(c)) {
        Input::Cord(located)
    } else {
        Input::Scope(Scope::Package { at: PathBuf::from("."), names: vec![word.to_string()] })
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Named {
    pub word: Option<String>,
    pub packages: Vec<String>,
    pub workspace: bool,
    pub manifest: Option<PathBuf>,
    pub path: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub release: bool,
    pub check: bool,
    pub quiet: bool,
    pub locked: bool,
    pub offline: bool,
    pub units: bool,
    pub program_args: Vec<String>,
}

impl Named {
    pub fn settings(&self, call: &Call) -> Settings<'static> {
        Settings { quiet: self.quiet, locked: self.locked, offline: self.offline, ..Settings::spore(call.clone()) }
    }
}

pub fn named(command: &str, args: &[String], takes: &str) -> Result<Named, String> {
    let mut named = Named::default();
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        let (flag, joined) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value = || joined.clone().or_else(|| words.next().cloned()).ok_or_else(|| format!("`{flag}` needs a value"));
        match flag {
            "--" if command == "run" => {
                named.program_args = words.by_ref().cloned().collect();
            }
            "--release" | "-r" => named.release = true,
            "--check" => named.check = true,
            "--quiet" | "-q" => named.quiet = true,
            "--locked" => named.locked = true,
            "--offline" => named.offline = true,
            "--frozen" => {
                named.locked = true;
                named.offline = true;
            }
            "--package" | "-p" => named.packages.push(value()?),
            "--workspace" | "--all" if command == "build" => named.workspace = true,
            "--units" if command == "build" => named.units = true,
            "--manifest-path" => named.manifest = Some(PathBuf::from(value()?)),
            "--path" if command == "install" => named.path = Some(PathBuf::from(value()?)),
            "--root" if command == "install" => named.root = Some(PathBuf::from(value()?)),
            "--force" | "-f" if command == "install" => {}
            flag if flag.starts_with('-') => return Err(format!("`spore {command}` does not take `{flag}`")),
            word if named.word.is_none() => named.word = Some(word.to_string()),
            _ => return Err(format!("`spore {command}` takes one {takes}")),
        }
    }
    Ok(named)
}

pub fn named_input(named: &Named, here: &Path, base: Option<&Path>, command: &str, takes: &str) -> Result<Input, String> {
    let manifest_dir = |manifest: &Path| manifest.parent().map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let at = || base.map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let names = named.packages.clone();
    Ok(match (&named.word, names.is_empty(), &named.manifest, named.workspace) {
        (word, true, None, false) => match input(word.as_deref(), here) {
            Input::Scope(Scope::Package { names, .. }) => Input::Scope(Scope::Package { at: at(), names }),
            other => other,
        },
        (None, true, None, true) => Input::Scope(Scope::Workspace),
        (None, false, None, false) => Input::Scope(Scope::Package { at: at(), names }),
        (None, true, Some(manifest), false) => Input::Scope(Scope::Directory(manifest_dir(manifest))),
        (None, false, Some(manifest), false) => Input::Scope(Scope::Package { at: manifest_dir(manifest), names }),
        _ => return Err(format!("`spore {command}` takes one {takes}")),
    })
}

pub(crate) const RUN_TAKES: &str = "Cord, directory, package or crate";
pub(crate) const BUILD_TAKES: &str = "directory, package or crate";

fn run_command(args: &[String], call: &Call, base: Option<&Path>) -> Result<u8, String> {
    let named = named("run", args, RUN_TAKES)?;
    acord_compile::check_facts(named.check);
    let settings = named.settings(call);
    match named_input(&named, &call.here, base, "run", RUN_TAKES)? {
        Input::Cord(path) if named.program_args.is_empty() => Ok(shown(run_file(&path)?, call)),
        Input::Cord(path) => Err(format!("{} is a Cord, and a Cord takes no arguments after `--`", path.display())),
        Input::Scope(scope) => {
            let built = workspace::build(Task::Run, &scope, &spore_compiler(call)?, &settings)?;
            Ok(exit_code(workspace::run(&built, &named.program_args, call)?))
        }
    }
}

fn build_command(args: &[String], call: &Call, base: Option<&Path>) -> Result<u8, String> {
    let (llvm_for, args) = match args {
        [flag, package, rest @ ..] if flag == "--llvm" => (Some(package.clone()), rest),
        [flag] if flag == "--llvm" => return Err("`--llvm` needs the package to compile with LLVM".to_string()),
        _ => (None, args),
    };
    let named = named("build", args, BUILD_TAKES)?;
    acord_compile::check_facts(named.check);
    let settings = named.settings(call);
    match named_input(&named, &call.here, base, "build", BUILD_TAKES)? {
        Input::Cord(path) => {
            Err(format!("`spore build` takes a directory, package or crate, and {} is none of those", path.display()))
        }
        Input::Scope(scope) => {
            let mut compiler = Compiler { llvm_for, ..spore_compiler(call)? };
            if named.units {
                compiler.rustflags.push(format!("-Cllvm-args={}", clif_module::FLAG));
            }
            let built = workspace::build(Task::Build, &scope, &compiler, &settings)?;
            if named.units {
                for unit in &built.units {
                    println!("{}", unit.display());
                }
                for searched in &built.native.searched {
                    println!("{SEARCHED} {searched}");
                }
                for linked in &built.native.linked {
                    println!("{LINKED} {linked}");
                }
            }
            Ok(0)
        }
    }
}

fn check_command(args: &[String], call: &Call, base: Option<&Path>) -> Result<u8, String> {
    let named = named("check", args, RUN_TAKES)?;
    acord_compile::check_facts(true);
    let settings = named.settings(call);
    match named_input(&named, &call.here, base, "check", RUN_TAKES)? {
        Input::Cord(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let stmts = acord_core::interp::parse_program(&acord_core::doc::cordial_source(&text)).map_err(|e| format!("{}: {e}", path.display()))?;
            match acord_compile::Decomposer::build(stmts, acord_core::interp::limits::Limits::default()) {
                Ok(_) => {
                    call.line(&call.style().line("Checked", &path.display().to_string()));
                    Ok(0)
                }
                Err(why) => Err(format!("{}: {why}", path.display())),
            }
        }
        Input::Scope(scope) => {
            workspace::build(Task::Build, &scope, &spore_compiler(call)?, &settings)?;
            Ok(0)
        }
    }
}

fn help_command(args: &[String], call: &Call) -> Result<u8, String> {
    match args {
        [] => help::show(None, false, None, call),
        [info] if info == "--info" => help::show(None, true, None, call),
        [info, term] if info == "--info" => help::show(None, true, Some(term), call),
        [term] if term.starts_with("--") => Err(format!("`spore help` does not take `{term}`")),
        [command] => help::show(Some(command), false, None, call),
        _ => Err("`spore help` takes one command, or `--info` and a term".to_string()),
    }
}

fn clean_command(args: &[String], call: &Call) -> Result<u8, String> {
    if args.len() > 1 {
        return Err("`spore clean` takes one directory, package or crate".to_string());
    }
    match input(args.first().map(String::as_str), &call.here) {
        Input::Cord(path) => {
            Err(format!("`spore clean` takes a directory, package or crate, and {} is none of those", path.display()))
        }
        Input::Scope(scope) => {
            workspace::clean(&scope, &plain_compiler(call)?, &Settings::spore(call.clone()))?;
            Ok(0)
        }
    }
}

type Change = fn(&Scope, &[String], &Compiler, &Settings) -> Result<(), String>;

fn changed(command: &str, crates: &[String], change: Change, call: &Call) -> Result<u8, String> {
    if crates.is_empty() {
        return Err(format!("`spore {command}` needs a crate, such as `spore {command} glam`"));
    }
    change(&Scope::Here, crates, &plain_compiler(call)?, &Settings::spore(call.clone()))?;
    Ok(0)
}

fn metadata_command(args: &[String], call: &Call) -> Result<u8, String> {
    let mut asked = workspace::Asked {
        manifest: None,
        features: Vec::new(),
        all_features: false,
        default_features: true,
        no_deps: false,
        version: 1,
        platforms: Vec::new(),
    };
    let mut settings = Settings { quiet: true, ..Settings::spore(call.clone()) };
    let mut at = 0;
    while at < args.len() {
        let (flag, joined) = match args[at].split_once('=') {
            Some((flag, value)) => (flag, Some(value.to_string())),
            None => (args[at].as_str(), None),
        };
        at += 1;
        let mut value = || -> Result<String, String> {
            if let Some(value) = &joined {
                return Ok(value.clone());
            }
            at += 1;
            args.get(at - 1).cloned().ok_or_else(|| format!("`{flag}` needs a value"))
        };
        match flag {
            "--all-features" => asked.all_features = true,
            "--no-default-features" => asked.default_features = false,
            "--no-deps" => asked.no_deps = true,
            "--locked" => settings.locked = true,
            "--offline" => settings.offline = true,
            "--frozen" => {
                settings.locked = true;
                settings.offline = true;
            }
            "--features" | "-F" => asked.features.push(value()?),
            "--format-version" => {
                let version = value()?;
                asked.version = version.parse().map_err(|_| format!("`{version}` is not a metadata version"))?;
            }
            "--filter-platform" => asked.platforms.push(value()?),
            "--manifest-path" => asked.manifest = Some(PathBuf::from(value()?)),
            other => return Err(format!("`spore metadata` does not take `{other}`")),
        }
    }
    call.print(&format!("{}\n", workspace::metadata(&asked, &plain_compiler(call)?, &settings)?));
    Ok(0)
}

pub fn spore_compiler(call: &Call) -> Result<Compiler, String> {
    toolchain::provide(call)?;
    let (backend, sysroot) = match &call.code_generator {
        call::CodeGenerator::Carried => code_generator(call)?,
        call::CodeGenerator::Installed(spore) => asked_for_code_generator(call, spore)?,
    };
    Ok(Compiler {
        rustc: toolchain::rustc(call)?,
        libraries: toolchain::libraries(call)?,
        sysroot: Some(sysroot),
        rustflags: through_cranelift(&backend),
        llvm_for: None,
    })
}

pub const RUSTC_UNOPTIMIZED: &str = "-Zmir-opt-level=0";

pub const OPT_LEVEL: &str = "0";

pub const LLVM_OPT_LEVEL: &str = "3";

pub fn through_cranelift(backend: &str) -> Vec<String> {
    vec![format!("-Zcodegen-backend={backend}"), RUSTC_UNOPTIMIZED.to_string()]
}

fn code_generator(call: &Call) -> Result<(String, PathBuf), String> {
    let home = spore_home()?;
    let backend = backend::provide(call, &home)?;
    let fork = Compiler {
        rustc: toolchain::rustc(call)?,
        libraries: toolchain::libraries(call)?,
        sysroot: None,
        rustflags: through_cranelift(&backend),
        llvm_for: None,
    };
    let staged = Path::new(&backend);
    let sysroot = sysroot::provide(staged, &fork, &home, call)?;
    let keep = sysroot.file_name().ok_or_else(|| format!("{} names no sysroot", sysroot.display()))?;
    sysroot::prune(&home, keep, call)?;
    Ok((backend, sysroot))
}

fn asked_for_code_generator(call: &Call, spore: &Path) -> Result<(String, PathBuf), String> {
    let asked = call.command(spore).arg(CODE_GENERATOR).output().map_err(|e| format!("{} would not start: {e}", spore.display()))?;
    let said = String::from_utf8_lossy(&asked.stdout).into_owned();
    let lines: Vec<&str> = said.lines().collect();
    match (asked.status.success(), lines.as_slice()) {
        (true, [backend, sysroot]) => {
            let _lock = read::locked(&backend::home(&spore_home()?), call)?;
            sysroot::hold(Path::new(backend))?;
            Ok((backend.to_string(), PathBuf::from(sysroot)))
        }
        _ => Err(format!("{} gave no code generator: {}", spore.display(), String::from_utf8_lossy(&asked.stderr).trim_end())),
    }
}

const CODE_GENERATOR: &str = "code-generator";
pub const SEARCHED: &str = "link-search";
pub const LINKED: &str = "link-lib";

fn code_generator_command(call: &Call) -> Result<u8, String> {
    toolchain::provide(call)?;
    let (backend, sysroot) = code_generator(call)?;
    println!("{backend}\n{}", sysroot.display());
    Ok(0)
}

pub(crate) fn plain_compiler(call: &Call) -> Result<Compiler, String> {
    toolchain::provide(call)?;
    Ok(Compiler {
        rustc: toolchain::rustc(call)?,
        libraries: toolchain::libraries(call)?,
        sysroot: None,
        rustflags: Vec::new(),
        llvm_for: None,
    })
}

fn workspace_command(command: &str, args: &[String], call: &Call, expanding: &mut Vec<String>) -> Result<u8, String> {
    if let Some(status) = learn::run(command, args, call)? {
        return Ok(status);
    }
    let home = spore_home()?;
    let call = &as_cargo::standing_in(call, &home)?;
    match aliases::found(command, args, call, &home)? {
        aliases::Found::Bash(mut bash) => {
            let status = call.shown(&mut bash).map_err(|e| format!("spore could not start bash: {e}"))?;
            Ok(exit_code(status))
        }
        aliases::Found::Alias(alias, args) => aliased(&alias, &args, call, expanding),
    }
}

fn aliased(alias: &aliases::Alias, args: &[String], call: &Call, expanding: &mut Vec<String>) -> Result<u8, String> {
    if expanding.contains(&alias.name) {
        expanding.push(alias.name.clone());
        return Err(format!("the cargo alias `{}` expands back to itself: {}", alias.name, expanding.join(" → ")));
    }
    expanding.push(alias.name.clone());
    dispatch(&alias.expanded(args), call, Some(&alias.base), expanding)
}

pub(crate) fn spore_home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".spore"))
        .ok_or_else(|| "spore keeps its templates in ~/.spore, and HOME is not set".to_string())
}

fn exit_code(status: ExitStatus) -> u8 {
    status.code().map_or(1, |code| code as u8)
}

fn shown(printed: Printed, call: &Call) -> u8 {
    call.print(&printed.out);
    call.say(&printed.err);
    if printed.err.is_empty() { 0 } else { 1 }
}

pub fn run_file(path: &Path) -> Result<Printed, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut interp = Interpreter::new();
    let beside = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    interp.scan_module_dir(beside).map_err(|e| format!("{}: {e}", beside.display()))?;
    interp.set_document_dir(beside);
    run_in(&mut interp, &path.display().to_string(), &text)
}

pub fn run_text(name: &str, text: &str) -> Result<Printed, String> {
    run_in(&mut Interpreter::new(), name, text)
}

fn run_in(interp: &mut Interpreter, name: &str, text: &str) -> Result<Printed, String> {
    interp.stop_at_first_error();
    let ran = run_cord(interp, text).map_err(|e| format!("{name}: {e}"))?;
    Ok(printed(name, &ran))
}

pub fn printed(name: &str, ran: &DocumentResult) -> Printed {
    let out = ran.results.iter().map(|r| format!("{}\n", r.result)).collect();
    let err = ran.errors.iter().map(|e| format!("{name}:{}: {}\n", e.line + 1, e.error)).collect();
    Printed { out, err }
}

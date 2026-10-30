use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use acord_compile::run_cord;
use acord_core::eval::DocumentResult;
use acord_core::interp::Interpreter;

pub mod backend;
pub mod call;
pub mod command;
pub mod fresh;
pub mod jobs;
pub mod read;
pub mod script;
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
    let outcome = match args.first().map(String::as_str) {
        Some("run") => run_command(&args[1..], call),
        Some("build") => build_command(&args[1..], call),
        Some("clean") => clean_command(&args[1..], call),
        Some("add") => changed("add", &args[1..], workspace::add, call),
        Some("remove") => changed("remove", &args[1..], workspace::remove, call),
        Some("metadata") => metadata_command(&args[1..], call),
        Some(other) => template_command(other, &args[1..], call),
        None => Err("spore needs a command, such as `run` or `build`".to_string()),
    };
    outcome.unwrap_or_else(|why| {
        call.line(&why);
        1
    })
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
        Input::Scope(Scope::Package(word.to_string()))
    }
}

fn run_command(args: &[String], call: &Call) -> Result<u8, String> {
    let (inputs, program_args) = match args.iter().position(|arg| arg == "--") {
        Some(dashes) => (&args[..dashes], &args[dashes + 1..]),
        None => (args, &[][..]),
    };
    if inputs.len() > 1 {
        return Err("`spore run` takes one Cord, directory, package or crate".to_string());
    }
    match input(inputs.first().map(String::as_str), &call.here) {
        Input::Cord(path) if program_args.is_empty() => Ok(shown(run_file(&path)?, call)),
        Input::Cord(path) => Err(format!("{} is a Cord, and a Cord takes no arguments after `--`", path.display())),
        Input::Scope(scope) => {
            let built = workspace::build(Task::Run, &scope, &spore_compiler(call)?, &Settings::spore(call.clone()))?;
            Ok(exit_code(workspace::run(&built, program_args, call)?))
        }
    }
}

fn build_command(args: &[String], call: &Call) -> Result<u8, String> {
    let (llvm_for, args) = match args {
        [flag, package, rest @ ..] if flag == "--llvm" => (Some(package.clone()), rest),
        [flag] if flag == "--llvm" => return Err("`--llvm` needs the package to compile with LLVM".to_string()),
        _ => (None, args),
    };
    if args.len() > 1 {
        return Err("`spore build` takes one directory, package or crate".to_string());
    }
    match input(args.first().map(String::as_str), &call.here) {
        Input::Cord(path) => {
            Err(format!("`spore build` takes a directory, package or crate, and {} is none of those", path.display()))
        }
        Input::Scope(scope) => {
            let compiler = Compiler { llvm_for, ..spore_compiler(call)? };
            workspace::build(Task::Build, &scope, &compiler, &Settings::spore(call.clone()))?;
            Ok(0)
        }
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
    let home = spore_home()?;
    let backend = backend::provide(call, &home)?;
    let fork = Compiler {
        rustc: toolchain::rustc(call)?,
        libraries: toolchain::libraries(call)?,
        sysroot: None,
        rustflags: vec![format!("-Zcodegen-backend={backend}")],
        llvm_for: None,
    };
    let sysroot = sysroot::provide(Path::new(&backend), &fork, &home, call)?;
    Ok(Compiler { sysroot: Some(sysroot), ..fork })
}

fn plain_compiler(call: &Call) -> Result<Compiler, String> {
    toolchain::provide(call)?;
    Ok(Compiler {
        rustc: toolchain::rustc(call)?,
        libraries: toolchain::libraries(call)?,
        sysroot: None,
        rustflags: Vec::new(),
        llvm_for: None,
    })
}

fn template_command(command: &str, args: &[String], call: &Call) -> Result<u8, String> {
    let home = spore_home()?;
    let (root, target) = workspace::located(&plain_compiler(call)?, &Settings::spore(call.clone()))?;
    let mut bash = templates::prepare(&home, &root, &target, command, args, call)?;
    let status = call.shown(&mut bash).map_err(|e| format!("spore could not start bash: {e}"))?;
    Ok(exit_code(status))
}

fn spore_home() -> Result<PathBuf, String> {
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

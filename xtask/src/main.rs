mod chain;
mod console;
mod fonts;
mod progress;
mod release;

use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const KNOWN_PLATFORMS: &[&str] = &["macos", "windows", "linux", "ios", "android"];

const IOS: [&str; 2] = ["aarch64-apple-ios", "aarch64-apple-ios-sim"];

enum Source {
    Members(&'static [&'static str]),
    Fork { dir: &'static str },
    Compiler { dir: &'static str, stage: &'static str },
}

impl Source {
    fn is_fork(&self) -> bool {
        !matches!(self, Source::Members(_))
    }

    fn title(&self) -> &'static str {
        match self {
            Source::Members(_) => "Sapling",
            Source::Fork { .. } => "Spore",
            Source::Compiler { .. } => "Cordial",
        }
    }
}

struct Tool {
    var: &'static str,
    command: &'static str,
    source: Source,
    binaries: &'static [&'static str],
}

const TOOLS: &[Tool] = &[
    Tool { var: "ACORD_SAPLING", command: "install-sapling", source: Source::Members(&["sapling-view"]), binaries: &["sapling-view"] },
    Tool { var: "ACORD_SPORE", command: "install-spore", source: Source::Fork { dir: "spore" }, binaries: &["spore"] },
    Tool {
        var: "ACORD_SPORE",
        command: "install-cordial",
        source: Source::Compiler { dir: "cordial", stage: "host/stage1" },
        binaries: &["sapling", "cargo-sapling"],
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Off,
    Build,
    Install,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Build,
    Install,
}

fn main() -> ExitCode {
    let _unpaused = console::Unpaused::new();
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");

    if cmd.is_empty() || cmd == "help" || cmd == "--help" || cmd == "-h" {
        print_help();
        return ExitCode::from(2);
    }

    let extra_args: Vec<&String> = args.iter().skip(1).collect();
    let (action, platform) = parse(cmd);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask manifest must have a parent")
        .to_path_buf();

    if action == "bootstrap" {
        let environment = env::var("ACORD_SPORE").ok();
        return match bootstrap_asked(&args[1..], environment.as_deref()) {
            Ok(Asked { level: 0, .. }) => ExitCode::SUCCESS,
            Ok(asked) => finished(bootstrapped(&repo_root, &asked)),
            Err(why) => {
                eprintln!("{why}");
                ExitCode::from(2)
            }
        };
    }

    if cmd == "spore-init" {
        return finished(chain::initialized(&target_dir(&repo_root)));
    }

    if let Some(tool) = TOOLS.iter().find(|t| t.command == action) {
        return finished(build_tools(&repo_root, &[(tool, Step::Install)]).and_then(|()| install_tool(&repo_root, tool)));
    }

    let tool_steps = match tool_steps(&action, &platform) {
        Ok(steps) => steps,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let installing = action == "install" && platform == current_platform();
    let installs_fonts = match installing.then(fonts::wanted).unwrap_or(Ok(false)) {
        Ok(installs) => installs,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };

    let (script, runner) = match platform.as_str() {
        "windows" => (
            repo_root.join(format!("scripts/windows/{action}.ps1")),
            vec![
                "powershell",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ],
        ),
        "linux" | "macos" | "ios" => (
            repo_root.join(format!("scripts/{platform}/{action}.sh")),
            vec!["bash"],
        ),
        other => {
            eprintln!("unknown platform: {other}");
            return ExitCode::from(2);
        }
    };

    if !script.exists() {
        eprintln!("script not found: {}", script.display());
        return ExitCode::from(1);
    }

    let mut command = Command::new(runner[0]);
    for arg in &runner[1..] {
        command.arg(arg);
    }
    command.arg(&script);
    for a in &extra_args {
        command.arg(a.as_str());
    }
    command.current_dir(&repo_root);
    command.env("ACORD_TOOL_PACKAGES", tool_packages(&tool_steps).join(" "));

    let hands_over = script_compiles(&action) && !run_by_spore();
    let installs_spore = tool_steps.iter().any(|(tool, step)| tool.source.is_fork() && *step == Step::Install);
    if hands_over && !installs_spore && !spore_is_installed() {
        eprintln!("Acord is built by spore, which isn't installed. `cargo spore-init` installs it.");
        return ExitCode::from(1);
    }

    if let Err(code) = chain::submodules_ready(&repo_root, &[]).and_then(|()| build_forks(&repo_root, &|dir| repo_root.join(dir), &tool_steps)) {
        return code;
    }
    if let Err(code) = install_tools(&repo_root, &tool_steps, Source::is_fork) {
        return code;
    }


    if hands_over {
        return finished(handed_to_spore(&repo_root, &args));
    }

    let extra_display = if extra_args.is_empty() {
        String::new()
    } else {
        format!(
            " {}",
            extra_args.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
        )
    };
    eprintln!("→ {} {}{}", runner.join(" "), script.display(), extra_display);
    if let Err(code) = outcome(command.status(), &script.display().to_string()) {
        return code;
    }
    if installs_fonts {
        if let Err(why) = fonts::install(&repo_root) {
            eprintln!("{why}");
            return ExitCode::from(1);
        }
    }
    #[cfg(not(windows))]
    if installing {
        if let Err(why) = installed_app().and_then(|app| acord_setup::command::install(&app)) {
            eprintln!("{why}");
            return ExitCode::from(1);
        }
    }
    if let Err(code) = install_tools(&repo_root, &tool_steps, |source| !source.is_fork()) {
        return code;
    }
    #[cfg(not(windows))]
    if installing {
        if let Err(why) = record_setup(installs_fonts, &tool_steps) {
            eprintln!("{why}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

/// what `bootstrap` was asked to do with spore and Cordial: 0 nothing, 1 build, 2 build and install
pub fn toolchain_asked(args: &[String], environment: Option<&str>) -> Result<u8, String> {
    let level = match args {
        [] => level("ACORD_SPORE", Some(environment.unwrap_or("2")))?,
        [flag] => match flag.strip_prefix("--toolchain=") {
            Some(value) => level("--toolchain", Some(value))?,
            None => return Err(format!("bootstrap takes `--toolchain=0`, `1` or `2`, not `{flag}`")),
        },
        _ => return Err("bootstrap takes one option, `--toolchain=0`, `1` or `2`".to_string()),
    };
    Ok(level as u8)
}

/// what `bootstrap` was asked for: how far to go, and the clone of spore's or Cordial's it was started from
#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    pub level: u8,
    pub started_in: Option<(&'static str, PathBuf)>,
}

impl Asked {
    fn step(&self) -> Step {
        if self.level == 1 { Step::Build } else { Step::Install }
    }

    /// where a fork's source is
    fn source(&self, repo_root: &Path, dir: &str) -> PathBuf {
        match &self.started_in {
            Some((started, folder)) if *started == dir => folder.clone(),
            _ => repo_root.join(dir),
        }
    }
}

pub fn bootstrap_asked(args: &[String], environment: Option<&str>) -> Result<Asked, String> {
    let forks = [("--spore=", "spore"), ("--cordial=", "cordial")];
    let started = |arg: &String| forks.iter().find_map(|(flag, dir)| Some((*dir, PathBuf::from(arg.strip_prefix(flag)?))));
    let others: Vec<String> = args.iter().filter(|arg| started(arg).is_none()).cloned().collect();
    Ok(Asked { level: toolchain_asked(&others, environment)?, started_in: args.iter().find_map(started) })
}

/// brings this clone to the latest commit, then builds and installs all of it, from nothing but cargo
fn bootstrapped(repo_root: &Path, asked: &Asked) -> Result<(), ExitCode> {
    let step = asked.step();
    if let Some((_, folder)) = &asked.started_in {
        chain::caught_up(folder)?;
    }
    if chain::caught_up(repo_root)? {
        eprintln!("This clone is now at the latest commit. Starting again from there.");
        let mut again = Command::new("cargo");
        again.args(["xtask", "bootstrap", &format!("--toolchain={}", asked.level)]).current_dir(repo_root);
        if let Some((dir, folder)) = &asked.started_in {
            again.arg(format!("--{dir}={}", folder.display()));
        }
        return outcome(again.status(), "cargo");
    }
    let forks: Vec<&Tool> = TOOLS.iter().filter(|tool| tool.source.is_fork()).collect();
    let installs_acord = step == Step::Install && asked.started_in.is_none();
    let unneeded: Vec<&str> = asked.started_in.iter().flat_map(|(dir, _)| [*dir, "benchmarks"]).collect();
    let mut steps = progress::Steps::new(1 + usize::from(chain::BUILT_BY.is_some()) + forks.len() + usize::from(installs_acord));
    eprintln!("Building everything from source. This can take more than an hour.");
    steps.step("Downloading the source", || chain::submodules_ready(repo_root, &unneeded))?;
    if let Some(place) = &chain::BUILT_BY {
        steps.step(&format!("Installing Spore and Cordial {}", place.tag), || chain::installed(place, &target_dir(repo_root)))?;
    }
    for tool in forks {
        steps.step(&format!("Building {}", tool.source.title()), || {
            build_forks(repo_root, &|dir| asked.source(repo_root, dir), &[(tool, step)])?;
            install_tools(repo_root, &[(tool, step)], Source::is_fork)
        })?;
    }
    if installs_acord {
        steps.step("Building Acord", || handed_to_spore(repo_root, &["install".to_string()]))?;
    }
    eprintln!("\nFinished in {}.", steps.taken());
    if installs_acord {
        eprintln!("Spore, Cordial and Acord are installed.");
    }
    if step == Step::Install && !installs_acord {
        eprintln!("Spore and Cordial are installed.");
    }
    Ok(())
}

/// runs the same command again with spore, which builds what cargo can't
fn handed_to_spore(repo_root: &Path, args: &[String]) -> Result<(), ExitCode> {
    eprintln!("→ spore xtask {}", args.join(" "));
    let mut spore = installed_spore()?;
    spore.arg("xtask").args(args).current_dir(repo_root).env_remove("ACORD_SPORE");
    outcome(spore.status(), "spore")
}

/// the spore in `~/.cargo/bin`, free of the settings cargo gives what it runs
fn installed_spore() -> Result<Command, ExitCode> {
    let bin = cargo_bin().map_err(|why| {
        eprintln!("{why}");
        ExitCode::from(1)
    })?;
    let mut spore = Command::new(bin.join(format!("spore{}", env::consts::EXE_SUFFIX)));
    spore.env_remove("CARGO").env_remove("RUSTUP_TOOLCHAIN");
    Ok(spore)
}

fn script_compiles(action: &str) -> bool {
    ["build", "install", "debug", "package"].iter().any(|compiling| action.starts_with(compiling))
}

fn run_by_spore() -> bool {
    env::var_os("CARGO").is_some_and(|cargo| {
        let cargo = Path::new(&cargo);
        let stands_in = acord_setup::places::spore_toolchain().is_ok_and(|toolchain| cargo.parent() == Some(&toolchain.with_file_name("cargo")));
        stands_in || cargo.file_stem().is_some_and(|name| name == "spore")
    })
}

fn spore_is_installed() -> bool {
    let toolchain = acord_setup::places::spore_toolchain().is_ok_and(|toolchain| toolchain.join("built").is_file());
    toolchain && cargo_bin().is_ok_and(|bin| bin.join(format!("spore{}", env::consts::EXE_SUFFIX)).is_file())
}

fn parse(cmd: &str) -> (String, String) {
    if let Some(idx) = cmd.rfind('-') {
        let suffix = &cmd[idx + 1..];
        if KNOWN_PLATFORMS.contains(&suffix) {
            return (cmd[..idx].to_string(), suffix.to_string());
        }
    }
    (cmd.to_string(), current_platform().to_string())
}

fn current_platform() -> &'static str {
    match env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        other => {
            eprintln!("unsupported OS: {other}");
            std::process::exit(2);
        }
    }
}

fn tool_steps(action: &str, platform: &str) -> Result<Vec<(&'static Tool, Step)>, String> {
    if platform != current_platform() || !matches!(action, "build" | "install") {
        return Ok(Vec::new());
    }
    let mut steps = Vec::new();
    for tool in TOOLS {
        if let Some(step) = step(action, level(tool.var, env::var(tool.var).ok().as_deref())?) {
            steps.push((tool, step));
        }
    }
    Ok(steps)
}

fn level(var: &str, value: Option<&str>) -> Result<Level, String> {
    match value {
        None | Some("0") => Ok(Level::Off),
        Some("1") => Ok(Level::Build),
        Some("2") => Ok(Level::Install),
        Some(other) => Err(format!("{var} is `{other}`; it takes 0, 1 or 2")),
    }
}

fn step(action: &str, level: Level) -> Option<Step> {
    match (level, action) {
        (Level::Off, _) => None,
        (Level::Install, "install") => Some(Step::Install),
        _ => Some(Step::Build),
    }
}

fn tool_packages(tool_steps: &[(&Tool, Step)]) -> Vec<&'static str> {
    tool_steps
        .iter()
        .flat_map(|(tool, _)| match tool.source {
            Source::Members(packages) => packages,
            Source::Fork { .. } | Source::Compiler { .. } => &[],
        })
        .copied()
        .collect()
}

fn build_tools(repo_root: &Path, tool_steps: &[(&Tool, Step)]) -> Result<(), ExitCode> {
    let packages = tool_packages(tool_steps);
    if !packages.is_empty() {
        let mut args = vec!["build".to_string(), "--release".to_string()];
        for package in packages {
            args.extend(["-p".to_string(), package.to_string()]);
        }
        eprintln!("→ cargo {}", args.join(" "));
        outcome(cargo(repo_root, &args).status(), "cargo")?;
    }
    build_forks(repo_root, &|dir| repo_root.join(dir), tool_steps)
}

fn build_forks(repo_root: &Path, source: &dyn Fn(&str) -> PathBuf, tool_steps: &[(&Tool, Step)]) -> Result<(), ExitCode> {
    for (tool, _) in tool_steps {
        match tool.source {
            Source::Members(_) => {}
            Source::Fork { dir } => {
                let target = target_dir(repo_root).join(dir);
                eprintln!("→ cargo build --release --locked (in {dir}, into {})", target.display());
                let mut command = match chain::BUILT_BY {
                    Some(_) if !run_by_spore() => installed_spore()?,
                    _ => Command::new("cargo"),
                };
                chain::claimed(&target, &source(dir).display().to_string())?;
                command.args(["build", "--release", "--locked"]).current_dir(source(dir)).env("CARGO_TARGET_DIR", &target);
                outcome(command.status(), "cargo")?;
            }
            Source::Compiler { dir, .. } => {
                let builds = target_dir(repo_root).join(dir);
                let mut args: Vec<String> = ["build", "--stage", "1", "library", "src/tools/cordial-driver", "src/tools/sapling", "rustdoc"].map(String::from).into();
                args.extend(["--build-dir", &builds.display().to_string(), "--set", "llvm.download-ci-llvm=true"].map(String::from));
                if cfg!(target_os = "macos") {
                    let host = format!("{}-apple-darwin", env::consts::ARCH);
                    let targets = [host.as_str(), IOS[0], IOS[1]].join(",");
                    args.extend(["--host".to_string(), host, "--target".to_string(), targets]);
                }
                eprintln!("→ ./x {} (in {dir})", args.join(" "));
                let mut command = bootstrap();
                chain::claimed(&builds, &source(dir).display().to_string())?;
                command.args(&args).current_dir(source(dir)).env_remove("RUSTC").env_remove("RUSTDOC");
                outcome(command.status(), "x")?;
            }
        }
    }
    Ok(())
}

fn bootstrap() -> Command {
    if cfg!(windows) {
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "x.ps1"]);
        return command;
    }
    Command::new("./x")
}

fn install_tools(repo_root: &Path,tool_steps: &[(&Tool, Step)], wanted: impl Fn(&Source) -> bool) -> Result<(), ExitCode> {
    tool_steps
        .iter()
        .filter(|(tool, step)| *step == Step::Install && wanted(&tool.source))
        .try_for_each(|(tool, _)| install_tool(repo_root, tool))
}

fn install_tool(repo_root: &Path, tool: &Tool) -> Result<(), ExitCode> {
    let placed = match tool.source {
        Source::Members(_) => install_binaries(&target_dir(repo_root), tool.binaries),
        Source::Fork { dir } => install_binaries(&target_dir(repo_root).join(dir), tool.binaries).and_then(|()| install_spore_library(repo_root)),
        Source::Compiler { dir, stage } => install_compiler(repo_root, &target_dir(repo_root).join(dir).join(stage)).and_then(|bin| install_from(&bin, tool.binaries)),
    };
    placed.map_err(|why| {
        eprintln!("{why}");
        ExitCode::from(1)
    })
}

fn install_binaries(built: &Path, binaries: &[&str]) -> Result<(), String> {
    install_from(&built.join("release"), binaries)
}

fn install_from(folder: &Path, binaries: &[&str]) -> Result<(), String> {
    let bin = acord_setup::places::made(cargo_bin()?)?;
    for name in binaries {
        let file = format!("{name}{}", env::consts::EXE_SUFFIX);
        install_binary(&folder.join(&file), &bin.join(&file))?;
        eprintln!("installed {}", bin.join(&file).display());
    }
    Ok(())
}

fn install_published(bin: &Path, toolchain: &Path) -> Result<(), String> {
    install_from(bin, &["spore"])?;
    let dest = acord_setup::places::spore_toolchain()?;
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|why| format!("{}: {why}", dest.display()))?;
    }
    copy_tree(toolchain, &dest)?;
    eprintln!("installed {}", dest.display());
    install_from(&dest.join("bin"), &["sapling", "cargo-sapling"])
}

fn install_compiler(repo_root: &Path, stage: &Path) -> Result<PathBuf, String> {
    let dest = acord_setup::places::spore_toolchain()?;
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|why| format!("{}: {why}", dest.display()))?;
    }
    copy_tree(stage, &dest)?;
    std::fs::write(dest.join("built"), fingerprint(&dest)?).map_err(|why| format!("{}: {why}", dest.display()))?;
    install_spore_library(repo_root)?;
    install_leaf(repo_root, &dest.join("bin"))?;
    eprintln!("installed the cordial toolchain at {}", dest.display());
    Ok(dest.join("bin"))
}

/// puts spore's library beside the compiler's, once both have been built
fn install_spore_library(repo_root: &Path) -> Result<(), String> {
    use env::consts::{DLL_PREFIX, DLL_SUFFIX};
    let built = target_dir(repo_root).join("spore").join("release").join(format!("{DLL_PREFIX}cargo{DLL_SUFFIX}"));
    let beside = acord_setup::places::spore_toolchain()?.join(if cfg!(windows) { "bin" } else { "lib" });
    if !built.is_file() || !beside.is_dir() {
        return Ok(());
    }
    install_binary(&built, &beside.join(format!("{DLL_PREFIX}spore{DLL_SUFFIX}")))
}

/// a number that changes when the compiler or its standard library does, for spore to rebuild by
fn fingerprint(toolchain: &Path) -> Result<String, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let listed = |folder: &Path| -> Result<Vec<PathBuf>, String> {
        let entries = std::fs::read_dir(folder).map_err(|why| format!("{}: {why}", folder.display()))?;
        Ok(entries.flatten().map(|entry| entry.path()).collect())
    };
    let lib = toolchain.join("lib");
    let mut files = listed(&lib)?;
    for target in listed(&lib.join("rustlib"))?.into_iter().map(|target| target.join("lib")).filter(|lib| lib.is_dir()) {
        files.extend(listed(&target)?);
    }
    files.retain(|path| path.is_file());
    files.sort();
    let mut hasher = DefaultHasher::new();
    for file in files {
        std::fs::read(&file).map_err(|why| format!("{}: {why}", file.display()))?.hash(&mut hasher);
    }
    Ok(format!("{:016x}\n", hasher.finish()))
}

/// builds the Markdown writer `spore doc` runs, with the toolchain just installed
fn install_leaf(repo_root: &Path, bin: &Path) -> Result<(), String> {
    let target = target_dir(repo_root).join("leaf");
    let spore = cargo_bin()?.join(format!("spore{}", env::consts::EXE_SUFFIX));
    eprintln!("→ spore build --release (in leaf, into {})", target.display());
    let _ = std::fs::remove_dir_all(&target);
    let built = Command::new(&spore).args(["build", "--release"]).current_dir(repo_root.join("leaf")).env("CARGO_TARGET_DIR", &target).status();
    match built {
        Ok(status) if status.success() => {}
        Ok(status) => return Err(format!("leaf did not build: {status}")),
        Err(why) => return Err(format!("{}: {why}", spore.display())),
    }
    let file = format!("leaf{}", env::consts::EXE_SUFFIX);
    install_binary(&target.join("release").join(&file), &bin.join(&file))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let kind = std::fs::metadata(from).map_err(|why| format!("{}: {why}", from.display()))?;
    if !kind.is_dir() {
        return std::fs::copy(from, to).map(|_| ()).map_err(|why| format!("{} -> {}: {why}", from.display(), to.display()));
    }
    std::fs::create_dir_all(to).map_err(|why| format!("{}: {why}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|why| format!("{}: {why}", from.display()))? {
        let entry = entry.map_err(|why| format!("{}: {why}", from.display()))?;
        if entry.path().is_symlink() && entry.path().is_dir() {
            continue;
        }
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn install_binary(from: &Path, to: &Path) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|why| format!("{}: {why}", from.display()))?;
    acord_setup::places::replace(to, &bytes, acord_setup::places::Made::Program)
}

fn cargo_bin() -> Result<PathBuf, String> {
    if let Some(home) = env::var_os("CARGO_HOME") {
        return Ok(PathBuf::from(home).join("bin"));
    }
    let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(user).map(|home| PathBuf::from(home).join(".cargo").join("bin")).ok_or_else(|| format!("neither CARGO_HOME nor {user} is set"))
}

/// the folder everything is built in, as cargo finds it
fn target_dir(repo_root: &Path) -> PathBuf {
    built_in(repo_root, env::var_os("CARGO_TARGET_DIR").as_deref())
}

pub fn built_in(repo_root: &Path, named: Option<&OsStr>) -> PathBuf {
    repo_root.join(named.unwrap_or(OsStr::new("target")))
}

fn cargo(repo_root: &Path, args: &[String]) -> Command {
    let mut command = if cfg!(windows) {
        Command::new("cargo")
    } else {
        let mut bash = Command::new("bash");
        bash.args(["-c", "source scripts/_build-dirs.sh && exec cargo \"$@\"", "cargo"]);
        bash
    };
    command.args(args).current_dir(repo_root);
    command
}

fn outcome(status: std::io::Result<ExitStatus>, what: &str) -> Result<(), ExitCode> {
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(ExitCode::from(status.code().unwrap_or(1) as u8)),
        Err(e) => {
            eprintln!("failed to run {what}: {e}");
            Err(ExitCode::from(1))
        }
    }
}

fn finished(result: Result<(), ExitCode>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}

#[cfg(target_os = "macos")]
fn installed_app() -> Result<PathBuf, String> {
    Ok(PathBuf::from("/Applications/Acord.app"))
}

#[cfg(target_os = "macos")]
fn installed_executable() -> Result<PathBuf, String> {
    Ok(installed_app()?.join("Contents/MacOS/Acord"))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn installed_app() -> Result<PathBuf, String> {
    Ok(acord_setup::places::bin_home()?.join("Acord"))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn installed_executable() -> Result<PathBuf, String> {
    installed_app()
}

#[cfg(not(windows))]
fn record_setup(fonts: bool, tool_steps: &[(&Tool, Step)]) -> Result<(), String> {
    use acord_setup::record::{self, Choices, Record};
    let installs = |var: &str| tool_steps.iter().any(|(tool, step)| tool.var == var && *step == Step::Install);
    let choices = Choices { spore: installs("ACORD_SPORE") || spore_is_installed(), sapling: installs("ACORD_SAPLING"), command: true, fonts };
    let notes = record::notes_dir()?;
    record::write(&notes, &Record { build: record::build_of(&installed_executable()?)?, choices })
}

fn print_help() {
    eprintln!("usage: cargo xtask <command>");
    eprintln!();
    eprintln!("commands:");
    eprintln!("  spore-init         downloads spore and the cordial compiler for this platform and");
    eprintln!("                     installs them. `cargo spore-init` is the same thing");
    eprintln!("  bootstrap         the chain build: starts from the spore cargo can build, and uses it");
    eprintln!("                     to build and install the latest spore, cordial compiler and Acord");
    eprintln!("                       --toolchain=2      0=nothing 1=build 2=build and install: default");
    eprintln!("  build              release build for the current platform");
    eprintln!("  install            release build + install (macOS: /Applications)");
    eprintln!("                     and the acord command with its shell completions");
    eprintln!("  install-sapling    release build + install of sapling alone");
    eprintln!("  install-spore      release build + install of spore alone");
    eprintln!("  install-cordial    stage 1 build of the cordial compiler, installed as the cordial toolchain");
    eprintln!("  debug              debug build + foreground launch");
    eprintln!("  build-universal    universal binary for the current platform");
    eprintln!("  package            cross-compile + zip distributables");
    eprintln!("                       --all              all six targets");
    eprintln!("                       --target <name>    e.g. macos-aarch64, windows-x86_64");
    eprintln!();
    eprintln!("append -macos / -windows / -linux / -ios / -android to any command to force a platform.");
    eprintln!("  e.g. cargo xtask build-universal-macos");
    eprintln!();
    eprintln!("sapling and spore, set in the environment:");
    eprintln!("  ACORD_SAPLING      0=disable: default. 1=build 2=build and install system-wide");
    eprintln!("                     (when cargo xtask install or cargo xtask install-sapling is used only)");
    eprintln!("  ACORD_SPORE        0=disable: default. 1=build 2=build and install system-wide");
    eprintln!("                     (when cargo xtask install or cargo xtask install-spore is used only)");
    eprintln!("  e.g. export ACORD_SAPLING=2");
    eprintln!();
    eprintln!("fonts, set in the environment:");
    eprintln!("  ACORD_INSTALL_SYSTEM_FONTS  true=default. false=skip");
    eprintln!("                     cargo xtask install also installs pll, Unsigned and Signed");
    eprintln!("                     as system fonts for the current user");
    eprintln!();
    eprintln!("ios:");
    eprintln!("  cargo xtask select-ios    interactively pick the iPad / simulator to target");
    eprintln!("  cargo xtask build-ios     build the .app bundle for the iPad simulator");
    eprintln!("  cargo xtask install-ios   build + install + launch (uses selected target)");
    eprintln!();
    eprintln!("android:");
    eprintln!("  cargo xtask select-android  interactively pick the Android device / emulator (stub)");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is(got: Option<Step>, want: Option<Step>) -> Result<(), String> {
        match got == want {
            true => Ok(()),
            false => Err(format!("wanted {want:?}, got {got:?}")),
        }
    }

    #[test]
    fn level_two_installs_only_under_install() {
        is(step("build", Level::Install), Some(Step::Build))
            .expect("a build with the tool at 2 builds it and installs nothing");
        is(step("install", Level::Install), Some(Step::Build))
            .expect_err("an install with the tool at 2 installs it, so it does more than build");
    }
}

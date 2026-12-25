mod fonts;

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const KNOWN_PLATFORMS: &[&str] = &["macos", "windows", "linux", "ios", "android"];

enum Source {
    Members(&'static [&'static str]),
    Fork { dir: &'static str, target: &'static str },
    Compiler { dir: &'static str, stage: &'static str },
}

impl Source {
    fn is_fork(&self) -> bool {
        !matches!(self, Source::Members(_))
    }
}

struct Tool {
    var: &'static str,
    command: &'static str,
    source: Source,
    binaries: &'static [&'static str],
}

const TOOLS: &[Tool] = &[
    Tool { var: "ACORD_SAPLING", command: "install-sapling", source: Source::Members(&["sapling-cli", "sapling-view"]), binaries: &["sapling", "cargo-sapling", "sapling-view"] },
    Tool { var: "ACORD_SPORE", command: "install-spore", source: Source::Fork { dir: "spore", target: "/tmp/spore/target" }, binaries: &["spore"] },
    Tool {
        var: "ACORD_SPORE",
        command: "install-cordial",
        source: Source::Compiler { dir: "cordial", stage: "/tmp/cordial/build/host/stage1" },
        binaries: &[],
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

    let extra_display = if extra_args.is_empty() {
        String::new()
    } else {
        format!(
            " {}",
            extra_args.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
        )
    };
    eprintln!("→ {} {}{}", runner.join(" "), script.display(), extra_display);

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

    if let Err(code) = build_forks(&repo_root, &tool_steps) {
        return code;
    }
    if let Err(code) = install_tools(&repo_root, &tool_steps, Source::is_fork) {
        return code;
    }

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
    build_forks(repo_root, tool_steps)
}

fn build_forks(repo_root: &Path, tool_steps: &[(&Tool, Step)]) -> Result<(), ExitCode> {
    for (tool, _) in tool_steps {
        match tool.source {
            Source::Members(_) => {}
            Source::Fork { dir, target } => {
                eprintln!("→ cargo +nightly build --release --locked (in {dir}, into {target})");
                let mut command = Command::new("cargo");
                command.args(["+nightly", "build", "--release", "--locked"]).current_dir(repo_root.join(dir)).env("CARGO_TARGET_DIR", target);
                outcome(command.status(), "cargo")?;
            }
            Source::Compiler { dir, .. } => {
                eprintln!("→ ./x build --stage 1 library src/tools/cordial-driver rustdoc (in {dir})");
                let mut command = Command::new("./x");
                command.args(["build", "--stage", "1", "library", "src/tools/cordial-driver", "rustdoc"]).current_dir(repo_root.join(dir)).env_remove("RUSTC").env_remove("RUSTDOC");
                outcome(command.status(), "x")?;
            }
        }
    }
    Ok(())
}

fn install_tools(repo_root: &Path, tool_steps: &[(&Tool, Step)], wanted: impl Fn(&Source) -> bool) -> Result<(), ExitCode> {
    tool_steps
        .iter()
        .filter(|(tool, step)| *step == Step::Install && wanted(&tool.source))
        .try_for_each(|(tool, _)| install_tool(repo_root, tool))
}

fn install_tool(repo_root: &Path, tool: &Tool) -> Result<(), ExitCode> {
    let placed = match tool.source {
        Source::Members(_) => target_dir(repo_root).and_then(|built| install_binaries(&built, tool.binaries)),
        Source::Fork { target, .. } => install_binaries(Path::new(target), tool.binaries),
        Source::Compiler { stage, .. } => install_compiler(repo_root, Path::new(stage)),
    };
    placed.map_err(|why| {
        eprintln!("{why}");
        ExitCode::from(1)
    })
}

fn install_binaries(built: &Path, binaries: &[&str]) -> Result<(), String> {
    let bin = acord_setup::places::made(cargo_bin()?)?;
    for name in binaries {
        let file = format!("{name}{}", env::consts::EXE_SUFFIX);
        install_binary(&built.join("release").join(&file), &bin.join(&file))?;
        eprintln!("installed {}", bin.join(&file).display());
    }
    Ok(())
}

fn install_compiler(repo_root: &Path, stage: &Path) -> Result<(), String> {
    let dest = acord_setup::places::spore_toolchain()?;
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|why| format!("{}: {why}", dest.display()))?;
    }
    copy_tree(stage, &dest)?;
    std::fs::write(dest.join("built"), fingerprint(&dest)?).map_err(|why| format!("{}: {why}", dest.display()))?;
    install_leaf(repo_root, &dest.join("bin"))?;
    eprintln!("installed the cordial toolchain at {}", dest.display());
    Ok(())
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
    const TARGET: &str = "/tmp/acord/leaf-target";
    let spore = cargo_bin()?.join(format!("spore{}", env::consts::EXE_SUFFIX));
    eprintln!("→ spore build --release (in leaf, into {TARGET})");
    let _ = std::fs::remove_dir_all(TARGET);
    let built = Command::new(&spore).args(["build", "--release"]).current_dir(repo_root.join("leaf")).env("CARGO_TARGET_DIR", TARGET).status();
    match built {
        Ok(status) if status.success() => {}
        Ok(status) => return Err(format!("leaf did not build: {status}")),
        Err(why) => return Err(format!("{}: {why}", spore.display())),
    }
    let file = format!("leaf{}", env::consts::EXE_SUFFIX);
    install_binary(&Path::new(TARGET).join("release").join(&file), &bin.join(&file))
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let kind = std::fs::metadata(from).map_err(|why| format!("{}: {why}", from.display()))?;
    if !kind.is_dir() {
        return std::fs::copy(from, to).map(|_| ()).map_err(|why| format!("{} -> {}: {why}", from.display(), to.display()));
    }
    std::fs::create_dir_all(to).map_err(|why| format!("{}: {why}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|why| format!("{}: {why}", from.display()))? {
        let entry = entry.map_err(|why| format!("{}: {why}", from.display()))?;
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

fn target_dir(repo_root: &Path) -> Result<PathBuf, String> {
    if cfg!(windows) {
        return Ok(env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo_root.join("target"), PathBuf::from));
    }
    let output = Command::new("bash")
        .args(["-c", "source scripts/_build-dirs.sh && printf %s \"$CARGO_TARGET_DIR\""])
        .current_dir(repo_root)
        .output()
        .map_err(|why| format!("bash: {why}"))?;
    match output.status.success() && !output.stdout.is_empty() {
        true => Ok(PathBuf::from(String::from_utf8_lossy(&output.stdout).into_owned())),
        false => Err("scripts/_build-dirs.sh named no build directory".to_string()),
    }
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
    let choices = Choices { spore: installs("ACORD_SPORE"), sapling: installs("ACORD_SAPLING"), command: true, fonts };
    let notes = record::notes_dir()?;
    record::write(&notes, &Record { build: record::build_of(&installed_executable()?)?, choices })
}

fn print_help() {
    eprintln!("usage: cargo xtask <command>");
    eprintln!();
    eprintln!("commands:");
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

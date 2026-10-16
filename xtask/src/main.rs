use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const KNOWN_PLATFORMS: &[&str] = &["macos", "windows", "linux", "ios", "android"];

struct Tool {
    var: &'static str,
    command: &'static str,
    packages: &'static [&'static str],
}

const TOOLS: &[Tool] = &[
    Tool { var: "ACORD_SAPLING", command: "install-sapling", packages: &["sapling-cli", "sapling-view"] },
    Tool { var: "ACORD_SPORE", command: "install-spore", packages: &["spore-cli"] },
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
        return finished(run_step(&repo_root, tool, Step::Install));
    }

    let tool_steps = match tool_steps(&action, &platform) {
        Ok(steps) => steps,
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

    if let Err(code) = outcome(command.status(), &script.display().to_string()) {
        return code;
    }
    for (tool, step) in tool_steps {
        if let Err(code) = run_step(&repo_root, tool, step) {
            return code;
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

fn cargo_runs(step: Step, packages: &[&str]) -> Vec<Vec<String>> {
    match step {
        Step::Build => {
            let mut args = vec!["build".to_string(), "--release".to_string()];
            for package in packages {
                args.extend(["-p".to_string(), package.to_string()]);
            }
            vec![args]
        }
        Step::Install => packages
            .iter()
            .map(|package| vec!["install".to_string(), "--path".to_string(), package.to_string()])
            .collect(),
    }
}

fn run_step(repo_root: &Path, tool: &Tool, step: Step) -> Result<(), ExitCode> {
    for args in cargo_runs(step, tool.packages) {
        eprintln!("→ cargo {}", args.join(" "));
        outcome(cargo(repo_root, &args).status(), "cargo")?;
    }
    Ok(())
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

fn print_help() {
    eprintln!("usage: cargo xtask <command>");
    eprintln!();
    eprintln!("commands:");
    eprintln!("  build              release build for the current platform");
    eprintln!("  install            release build + install (macOS: /Applications)");
    eprintln!("  install-sapling    release build + install of sapling alone");
    eprintln!("  install-spore      release build + install of spore alone");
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
    eprintln!("ios:");
    eprintln!("  cargo xtask select-ios    interactively pick the iPad / simulator to target");
    eprintln!("  cargo xtask build-ios     build the .app bundle for the iPad simulator");
    eprintln!("  cargo xtask install-ios   build + install + launch (uses selected target)");
    eprintln!("  cargo xtask xcodeproj-ios generate Acord.xcodeproj for finishing in Xcode");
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

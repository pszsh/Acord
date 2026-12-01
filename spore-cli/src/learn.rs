use std::collections::BTreeSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::call::Call;

pub const DEFAULT_TEMPLATE: &str = "Global";

const SKIP_DIRS: [&str; 7] = ["target", "node_modules", ".git", ".hg", ".svn", "__pycache__", ".cache"];
const HUGE_DIR: usize = 1500;
const MAX_PROBES: usize = 300;
const MAX_DEPTH: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum System {
    Cargo,
    CMake,
    Meson,
    Make,
    Gradle,
    DotNet,
    Go,
    Npm,
    Maven,
    Bazel,
    Unknown,
}

impl System {
    fn name(self) -> &'static str {
        match self {
            System::Cargo => "cargo",
            System::CMake => "cmake",
            System::Meson => "meson",
            System::Make => "make",
            System::Gradle => "gradle",
            System::DotNet => ".NET",
            System::Go => "go",
            System::Npm => "npm",
            System::Maven => "maven",
            System::Bazel => "bazel",
            System::Unknown => "unknown",
        }
    }

    fn base(self) -> &'static str {
        match self {
            System::Cargo => "cargo",
            System::CMake => "cmake",
            System::Meson => "meson",
            System::Make => "make",
            System::Gradle => "gradle",
            System::DotNet => "dotnet",
            System::Go => "go",
            System::Npm => "npm",
            System::Maven => "mvn",
            System::Bazel => "bazel",
            System::Unknown => "make",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    pub name: String,
    pub flags: Vec<String>,
    pub env: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weighted {
    pub token: String,
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub name: String,
    pub base: Vec<String>,
    pub help_token: String,
    pub build_token: String,
    pub install_token: String,
    pub system: System,
    pub source_dirs: Vec<String>,
    pub env: Vec<String>,
    pub commands: Vec<Learned>,
    pub help_tokens: Vec<Weighted>,
    pub trained_from: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Train,
    Expand,
    Tune,
    Cancel,
}

pub struct Prompter<'a> {
    lines: std::io::Lines<std::io::BufReader<std::io::StdinLock<'a>>>,
}

impl<'a> Default for Prompter<'a> {
    fn default() -> Self {
        Prompter { lines: std::io::BufReader::new(std::io::stdin().lock()).lines() }
    }
}

impl<'a> Prompter<'a> {
    pub fn step(&mut self) -> Option<String> {
        self.lines.next().map(|line| line.unwrap_or_default()).map(|line| line.trim().to_string())
    }

    pub fn ask(&mut self, prompt: &str, default: Option<&str>) -> Option<String> {
        print!("{prompt}");
        std::io::Write::flush(&mut std::io::stdout()).ok();
        match self.step() {
            Some(text) if !text.is_empty() => Some(text),
            _ => default.map(str::to_string),
        }
    }
}

pub fn learn_command(args: &[String], call: &Call) -> Result<u8, String> {
    let mut template: Option<String> = None;
    let mut config = false;
    let mut global = false;
    let mut at = 0;
    while at < args.len() {
        match args[at].as_str() {
            "-t" => {
                at += 1;
                template = Some(args.get(at).cloned().ok_or("`-t` needs a template name")?);
            }
            "--config" => config = true,
            "-g" | "--global" => global = true,
            other => return Err(format!("`spore learn` does not take `{other}`")),
        }
        at += 1;
    }
    let name = template.clone().or_else(|| configured_template(call, false)).unwrap_or_else(|| DEFAULT_TEMPLATE.to_string());
    if config {
        set_template(call, &name, global)?;
        call.line(&call.style().line("Template", &format!("`{name}`")));
        return Ok(0);
    }
    let mut prompter = Prompter::default();
    if prompter.step().is_none() {
        return Err("spore learn needs a keyboard".to_string());
    }
    let (system, source_dirs, env) = scan_listing(&call.here);
    call.line(&call.style().line("Detected", &format!("{} in {}", system.name(), call.here.display())));
    let base_text = prompter.ask(&format!("base tokens (blank: {}): ", system.base()), Some(system.base())).unwrap_or_default();
    let base: Vec<String> = base_text.split_whitespace().map(str::to_string).collect();
    if base.is_empty() {
        return Err("spore learn needs a base command, such as `cargo xtask`".to_string());
    }
    let help_token = prompter.ask("help token (blank: --help): ", Some("--help")).unwrap_or_default();
    let build_token = prompter.ask("build token (blank: build): ", Some("build")).unwrap_or_default();
    let install_token = prompter.ask("install token (blank: install): ", Some("install")).unwrap_or_default();
    let dir = training_dir(call, &mut prompter)?;
    if dir != call.here {
        copy_dir(&call.here, &dir)?;
    }
    let commands = crawl(&base, &help_token, &dir);
    if commands.is_empty() {
        return Err(format!("spore could not learn anything from `{} {}` in {}", base.join(" "), help_token, dir.display()));
    }
    call.line(&call.style().line("Learned", &format!("{} commands", commands.len())));
    let mut model = Model {
        name: name.clone(),
        base,
        help_token: help_token.clone(),
        build_token,
        install_token,
        system,
        source_dirs,
        env,
        commands,
        help_tokens: vec![Weighted { token: help_token, weight: 1.0 }],
        trained_from: vec![call.here.display().to_string()],
    };
    edit(&mut model, call, &mut prompter);
    let mode = pick_mode(call, &mut prompter);
    let Some(merged) = merge(load(&name)?, model, mode) else { return Ok(0) };
    save(&merged)?;
    call.line(&call.style().line("Saved", &format!("template `{}`", merged.name)));
    Ok(0)
}

fn training_dir(call: &Call, prompter: &mut Prompter) -> Result<PathBuf, String> {
    call.line("train here, or train in a different location?");
    call.line("1. here (WARNING: RISKY!)");
    let name = call.here.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "workspace".to_string());
    let elsewhere = std::env::temp_dir().join(name);
    call.line(&format!("2. different location ({} )", elsewhere.display()));
    match prompter.step().as_deref() {
        Some("1") | Some("here") => Ok(call.here.clone()),
        _ => {
            let chosen = prompter.ask("train in (blank: /tmp/<dirname>): ", Some(&elsewhere.display().to_string())).unwrap_or_default();
            Ok(PathBuf::from(chosen))
        }
    }
}

fn edit(model: &mut Model, call: &Call, prompter: &mut Prompter) {
    loop {
        call.line(&format!("base: {} — help: {} — build: {} — install: {}", model.base.join(" "), model.help_token, model.build_token, model.install_token));
        for (at, command) in model.commands.iter().enumerate() {
            let tail = [command.flags.join(" "), command.env.join(" ")].into_iter().filter(|tail| !tail.is_empty()).collect::<Vec<_>>().join(" — ");
            call.line(&format!("{}. {} {}", at + 1, command.name, tail));
        }
        call.line("number to edit, a to add, d to delete, t for tokens, q when done");
        call.line("To finish, exit the window after saving or discarding your changes.");
        let Some(choice) = prompter.step() else { return };
        match choice.as_str() {
            "q" => return,
            "a" => {
                if let Some(text) = prompter.ask("name and flags (space-separated): ", None) {
                    model.commands.push(parsed(&text));
                }
            }
            "d" => {
                if let Some(n) = prompter.step()
                    && let Ok(at) = n.parse::<usize>()
                    && (1..=model.commands.len()).contains(&at)
                {
                    model.commands.remove(at - 1);
                }
            }
            "t" => {
                if let Some(text) = prompter.ask("help token: ", Some(&model.help_token)) {
                    model.help_token = text;
                }
                if let Some(text) = prompter.ask("build token: ", Some(&model.build_token)) {
                    model.build_token = text;
                }
                if let Some(text) = prompter.ask("install token: ", Some(&model.install_token)) {
                    model.install_token = text;
                }
            }
            rest => {
                if let Ok(at) = rest.parse::<usize>()
                    && (1..=model.commands.len()).contains(&at)
                    && let Some(text) = prompter.ask("name and flags (space-separated, blank keeps): ", None)
                {
                    let fresh = parsed(&text);
                    if !fresh.name.is_empty() {
                        model.commands[at - 1] = fresh;
                    }
                }
            }
        }
    }
}

fn parsed(text: &str) -> Learned {
    let mut words = text.split_whitespace();
    let name = words.next().unwrap_or_default().to_string();
    let flags = words.filter(|word| word.starts_with('-')).map(str::to_string).collect();
    Learned { name, flags, env: Vec::new() }
}

fn pick_mode(call: &Call, prompter: &mut Prompter) -> Mode {
    call.line("1. Train (REPLACES ANY EXISTING TRAINING)");
    call.line("2. Expand (Add/Grow)");
    call.line("3. Fine-tune (Bias/Blend)");
    call.line("4. Cancel (DISCARDS)");
    match prompter.step().as_deref() {
        Some("1") | Some("train") | Some("t") => Mode::Train,
        Some("2") | Some("expand") | Some("e") => Mode::Expand,
        Some("3") | Some("fine-tune") | Some("f") => Mode::Tune,
        _ => Mode::Cancel,
    }
}

fn scan_listing(root: &Path) -> (System, Vec<String>, Vec<String>) {
    let mut system = System::Unknown;
    let mut env = Vec::new();
    if root.join("Cargo.toml").is_file() {
        system = System::Cargo;
    } else if root.join("CMakeLists.txt").is_file() {
        system = System::CMake;
        env = cmake_env(&root.join("CMakeLists.txt"));
    } else if root.join("meson.build").is_file() {
        system = System::Meson;
    } else if root.join("build.gradle").is_file() || root.join("build.gradle.kts").is_file() {
        system = System::Gradle;
    } else if root.join("go.mod").is_file() {
        system = System::Go;
    } else if root.join("package.json").is_file() {
        system = System::Npm;
    } else if root.join("pom.xml").is_file() {
        system = System::Maven;
    } else if root.join("BUILD").is_file() || root.join("BUILD.bazel").is_file() {
        system = System::Bazel;
    } else if root.join("Makefile").is_file() || root.join("makefile").is_file() {
        system = System::Make;
    }
    let mut dirs = Vec::new();
    walk(root, root, 3, &mut dirs);
    (system, dirs, env)
}

fn cmake_env(file: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("ENV{") {
        let after = &rest[at + 4..];
        match after.find('}') {
            Some(end) => {
                let name = after[..end].trim().to_string();
                if !name.is_empty() && !out.contains(&name) {
                    out.push(name);
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<String>) {
    if depth == 0 || out.len() >= 200 {
        return;
    }
    let entries: Vec<_> = std::fs::read_dir(dir).map(|entries| entries.flatten().collect()).unwrap_or_default();
    if entries.len() > HUGE_DIR {
        return;
    }
    for entry in entries {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = entry.path();
        out.push(path.strip_prefix(root).map(|path| path.display().to_string()).unwrap_or(name));
        walk(root, &path, depth - 1, out);
    }
}

fn crawl(base: &[String], help_token: &str, dir: &Path) -> Vec<Learned> {
    let Some(root_help) = probe(base, &[help_token.to_string()], dir) else { return Vec::new() };
    let mut known = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: Vec<(Vec<String>, String)> = vec![(Vec::new(), root_help)];
    let mut depth = 0;
    while !queue.is_empty() && seen.len() < MAX_PROBES && depth <= MAX_DEPTH {
        let mut next = Vec::new();
        for (path, help) in std::mem::take(&mut queue) {
            for word in words_of(&help) {
                if word == help_token || !seen.insert(format!("{}|{word}", path.join(" "))) {
                    continue;
                }
                let mut tail = path.clone();
                tail.push(word.clone());
                tail.push(help_token.to_string());
                let Some(out) = probe(base, &tail, dir) else { continue };
                known.push(Learned { name: word.clone(), flags: flags_of(&out).into_iter().collect(), env: env_of(&out).into_iter().collect() });
                if depth < MAX_DEPTH {
                    let mut sub = path.clone();
                    sub.push(word);
                    next.push((sub, out));
                }
            }
        }
        queue = next;
        depth += 1;
    }
    known
}

fn probe(base: &[String], tail: &[String], dir: &Path) -> Option<String> {
    let (exe, rest) = base.split_first()?;
    let mut command = Command::new(exe);
    command.args(rest).args(tail).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = command.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    match text.trim().is_empty() {
        true => None,
        false => Some(text),
    }
}

fn words_of(text: &str) -> Vec<String> {
    fn word_at(chars: &[char], at: usize) -> Option<String> {
        if at >= 1 && chars[at].is_ascii_alphabetic() && !is_word(chars[at - 1]) {
            let mut end = at + 1;
            while end < chars.len() && (chars[end].is_ascii_alphabetic() || chars[end] == '_' || chars[end] == '-') {
                end += 1;
            }
            let word: String = chars[at..end].iter().collect();
            if word.len() >= 2 {
                return Some(word);
            }
        }
        None
    }
    fn is_word(char: char) -> bool {
        char.is_ascii_alphanumeric() || char == '_' || char == '-'
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        for at in 1..chars.len() {
            if let Some(word) = word_at(&chars, at) {
                if seen.insert(word.clone()) {
                    out.push(word);
                }
                break;
            }
        }
    }
    out
}

fn flags_of(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] == '-' {
            if at + 1 < chars.len() && chars[at + 1] == '-' {
                let start = at + 2;
                let mut end = start;
                while end < chars.len() && (chars[end].is_ascii_lowercase() || chars[end].is_ascii_digit() || chars[end] == '-') {
                    end += 1;
                }
                if end > start {
                    out.insert(chars[at..end].iter().collect());
                }
                at = end;
                continue;
            }
            let short = at + 1 < chars.len() && chars[at + 1].is_ascii_alphanumeric();
            let standalone = at + 2 >= chars.len() || !(chars[at + 2].is_ascii_alphanumeric() || chars[at + 2] == '-' || chars[at + 2] == '_');
            if short && standalone && at + 1 < chars.len() {
                out.insert(format!("-{}", chars[at + 1]));
                at += 2;
                continue;
            }
        }
        at += 1;
    }
    out
}

fn env_of(text: &str) -> BTreeSet<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = BTreeSet::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at].is_ascii_uppercase() {
            let start = at;
            let mut end = at + 1;
            while end < chars.len() && (chars[end].is_ascii_uppercase() || chars[end].is_ascii_digit() || chars[end] == '_') {
                end += 1;
            }
            let word: String = chars[start..end].iter().collect();
            if word.len() >= 3 {
                out.insert(word);
            }
            at = end;
            continue;
        }
        at += 1;
    }
    out
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    if to == from {
        return Ok(());
    }
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    copy_into(from, to, true)
}

fn copy_into(from: &Path, to: &Path, top: bool) -> Result<(), String> {
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let name = entry.file_name();
        if top && name == ".spore" {
            continue;
        }
        let source = entry.path();
        let dest = to.join(&name);
        let kind = entry.file_type().map_err(|e| format!("{}: {e}", source.display()))?;
        if kind.is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&source).map_err(|e| format!("{}: {e}", source.display()))?;
                std::os::unix::fs::symlink(&target, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
            #[cfg(not(unix))]
            {
                std::fs::copy(&source, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
        } else if kind.is_dir() {
            std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            copy_into(&source, &dest, false)?;
        } else {
            std::fs::copy(&source, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    Ok(())
}

fn merge(old: Option<Model>, fresh: Model, mode: Mode) -> Option<Model> {
    match mode {
        Mode::Cancel => old,
        Mode::Train => Some(fresh),
        Mode::Expand | Mode::Tune => {
            let Some(mut old) = old else { return Some(fresh) };
            let blend = mode == Mode::Tune;
            for command in fresh.commands {
                match old.commands.iter_mut().find(|known| known.name == command.name) {
                    Some(have) => {
                        for flag in command.flags {
                            if !have.flags.contains(&flag) {
                                have.flags.push(flag);
                            }
                        }
                        for name in command.env {
                            if !have.env.contains(&name) {
                                have.env.push(name);
                            }
                        }
                    }
                    None => old.commands.push(command),
                }
            }
            for name in fresh.env {
                if !old.env.contains(&name) {
                    old.env.push(name);
                }
            }
            for dir in fresh.source_dirs {
                if !old.source_dirs.contains(&dir) {
                    old.source_dirs.push(dir);
                }
            }
            for token in fresh.help_tokens {
                match old.help_tokens.iter_mut().find(|known| known.token == token.token) {
                    Some(have) => have.weight = if blend { have.weight * 0.5 + token.weight * 0.5 } else { have.weight + token.weight },
                    None => old.help_tokens.push(Weighted { token: token.token, weight: if blend { token.weight * 0.5 } else { token.weight } }),
                }
            }
            old.help_tokens.sort_by(|a, b| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal));
            for from in fresh.trained_from {
                if !old.trained_from.contains(&from) {
                    old.trained_from.push(from);
                }
            }
            if fresh.system != System::Unknown {
                old.system = fresh.system;
            }
            Some(old)
        }
    }
}

pub fn run(command: &str, args: &[String], call: &Call) -> Result<Option<u8>, String> {
    let Some(model) = model_for(call)? else { return Ok(None) };
    let tail: Vec<String> = if !model.install_token.is_empty() && command == model.install_token {
        vec![model.install_token.clone()]
    } else if model.commands.iter().any(|known| known.name == command) {
        vec![command.to_string()]
    } else {
        return Ok(None);
    };
    let home = crate::spore_home()?;
    let call = &crate::as_cargo::standing_in(call, &home)?;
    let (exe, rest) = model.base.split_first().ok_or_else(|| format!("template `{}` has no base command", model.name))?;
    let mut run = call.command(exe);
    run.args(rest).args(&tail).args(args).current_dir(&call.here);
    let status = call.shown(&mut run).map_err(|e| format!("spore could not start {exe}: {e}"))?;
    Ok(Some(crate::exit_code(status)))
}

fn model_for(call: &Call) -> Result<Option<Model>, String> {
    let name = configured_template(call, false).unwrap_or_else(|| DEFAULT_TEMPLATE.to_string());
    load(&name)
}

fn load(name: &str) -> Result<Option<Model>, String> {
    let file = crate::spore_home()?.join("templates").join(format!("{name}.json"));
    if !file.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", file.display()))
}

fn save(model: &Model) -> Result<(), String> {
    let templates = crate::spore_home()?.join("templates");
    std::fs::create_dir_all(&templates).map_err(|e| format!("{}: {e}", templates.display()))?;
    let file = templates.join(format!("{}.json", model.name));
    let text = serde_json::to_string_pretty(model).map_err(|e| format!("spore could not write the template: {e}"))?;
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

fn configured_template(call: &Call, global: bool) -> Option<String> {
    let file = match global {
        true => crate::spore_home().ok()?.join("config.json"),
        false => call.here.join(".spore").join("config.json"),
    };
    let text = std::fs::read_to_string(&file).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("template")?.as_str().map(str::to_string)
}

fn set_template(call: &Call, name: &str, global: bool) -> Result<(), String> {
    let file = match global {
        true => crate::spore_home()?.join("config.json"),
        false => call.here.join(".spore").join("config.json"),
    };
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string(&serde_json::json!({ "template": name })).map_err(|e| format!("spore could not write the config: {e}"))?;
    std::fs::write(&file, format!("{text}\n")).map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod checks {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNT: AtomicUsize = AtomicUsize::new(0);

    fn scratch() -> PathBuf {
        let at = COUNT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("spore-learn-{}-{at}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch directory is made");
        dir
    }

    #[test]
    fn the_first_word_of_a_line_is_a_candidate() {
        let text = "  build    Build the project\n  install  Install it\n";
        assert_eq!(words_of(text), ["build", "install"]);
    }

    #[test]
    fn a_word_at_the_start_of_a_line_is_not_a_candidate() {
        let text = "build    makes the project\n  install  Install it\n";
        assert_eq!(words_of(text), ["makes", "install"]);
    }

    #[test]
    fn flags_and_env_are_scraped() {
        let text = "  --release  -r  CARGO_TARGET_DIR and OTHER_VAR\n";
        assert_eq!(flags_of(text).into_iter().collect::<Vec<_>>(), ["--release", "-r"]);
        assert_eq!(env_of(text).into_iter().collect::<Vec<_>>(), ["CARGO_TARGET_DIR", "OTHER_VAR"]);
    }

    #[test]
    fn a_cargo_manifest_means_cargo() {
        let dir = scratch();
        std::fs::write(dir.join("Cargo.toml"), "[package]\n").expect("a manifest is written");
        let (system, _, _) = scan_listing(&dir);
        assert_eq!(system, System::Cargo);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_copy_carries_the_tree() {
        let from = scratch();
        std::fs::create_dir_all(from.join("src")).expect("a folder is made");
        std::fs::write(from.join("src").join("main.rs"), "fn main() {}\n").expect("a file is written");
        std::fs::create_dir_all(from.join(".spore")).expect("a folder is made");
        let to = from.parent().expect("a parent is there").join(format!("spore-learn-copy-{}", std::process::id()));
        copy_dir(&from, &to).expect("the copy succeeds");
        assert!(to.join("src").join("main.rs").is_file());
        assert!(!to.join(".spore").exists());
        std::fs::remove_dir_all(&from).ok();
        std::fs::remove_dir_all(&to).ok();
    }

    fn fresh(name: &str) -> Model {
        Model {
            name: name.to_string(),
            base: vec!["cargo".to_string()],
            help_token: "--help".to_string(),
            build_token: "build".to_string(),
            install_token: "install".to_string(),
            system: System::Cargo,
            source_dirs: Vec::new(),
            env: Vec::new(),
            commands: vec![Learned { name: "build".to_string(), flags: vec!["--release".to_string()], env: Vec::new() }],
            help_tokens: vec![Weighted { token: "--help".to_string(), weight: 1.0 }],
            trained_from: Vec::new(),
        }
    }

    #[test]
    fn training_replaces() {
        let old = fresh("old");
        let got = merge(Some(old), fresh("new"), Mode::Train).expect("train keeps a model");
        assert_eq!(got.name, "new");
    }

    #[test]
    fn expanding_grows_the_weights() {
        let got = merge(Some(fresh("a")), fresh("a"), Mode::Expand).expect("expand keeps a model");
        assert_eq!(got.help_tokens[0].weight, 2.0);
    }

    #[test]
    fn fine_tuning_blends_the_weights() {
        let got = merge(Some(fresh("a")), fresh("a"), Mode::Tune).expect("tuning keeps a model");
        assert_eq!(got.help_tokens[0].weight, 1.0);
    }

    #[test]
    fn cancelling_leaves_the_model_alone() {
        let old = fresh("a");
        let got = merge(Some(old.clone()), fresh("b"), Mode::Cancel).expect("cancel keeps the old model");
        assert_eq!(got, old);
    }
}

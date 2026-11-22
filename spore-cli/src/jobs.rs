use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

use crate::call::ANSWERING;
use crate::command::{Invocation, Plan, dylib_path_var, hashed};
use crate::fresh::{self, Record};
use crate::read::Kind;
use crate::script;

pub struct Executed {
    pub compiles: Vec<String>,
    pub fingerprints: Vec<String>,
    pub ran: Vec<bool>,
    pub outputs: HashMap<usize, script::Output>,
}

enum Start {
    Fresh(Record),
    Dirty(Invocation, String),
}

struct Done {
    at: usize,
    command: String,
    result: std::io::Result<std::process::Output>,
}

pub struct Report<'a> {
    pub quiet: bool,
    pub announced: Option<&'a str>,
}

struct Status<'a> {
    call: &'a crate::call::Call,
    width: Option<usize>,
    shown: bool,
}

impl Status<'_> {
    fn line(&mut self, text: &str) {
        self.clear();
        self.call.line(text);
    }

    fn say(&mut self, text: &str) {
        self.clear();
        self.call.say(text);
    }

    fn clear(&mut self) {
        if self.shown {
            self.call.say("\r\x1b[2K");
            self.shown = false;
        }
    }

    fn show(&mut self, finished: usize, count: usize, running: &[&str]) {
        let Some(width) = self.width else { return };
        let mut text = format!("{:>12} {finished}/{count}: {}", "Building", running.join(", "));
        if text.chars().count() >= width {
            text = text.chars().take(width.saturating_sub(2)).collect::<String>() + "…";
        }
        self.call.say(&format!("\r\x1b[2K{text}"));
        self.shown = true;
    }
}

pub fn execute(plan: &Plan, report: Report) -> Result<Executed, String> {
    let quiet = report.quiet;
    let mut status = Status { call: plan.call, width: if quiet { None } else { plan.call.shell().err_width().progress_max_width() }, shown: false };
    let mut running_names: Vec<(usize, &str)> = Vec::new();
    let started = Instant::now();
    let units = &plan.units.units;
    let count = units.len();
    let deps: Vec<Vec<usize>> = units
        .iter()
        .map(|u| {
            let mut list: Vec<usize> = u.deps.iter().map(|d| d.unit).collect();
            list.sort();
            list.dedup();
            list
        })
        .collect();
    let mut waiting: Vec<usize> = deps.iter().map(Vec::len).collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (at, list) in deps.iter().enumerate() {
        for &dep in list {
            dependents[dep].push(at);
        }
    }
    let mut ready: Vec<usize> = (0..count).filter(|&at| waiting[at] == 0).collect();
    let mut executed = Executed {
        compiles: Vec::new(),
        fingerprints: vec![String::new(); count],
        ran: vec![false; count],
        outputs: HashMap::new(),
    };
    let mut announced: HashSet<usize> = HashSet::new();
    let mut finished = 0;
    let mut running = 0;
    let mut failure: Option<String> = None;
    let (sender, receiver) = mpsc::channel::<Done>();
    loop {
        while failure.is_none() && running < plan.jobs {
            let Some(at) = ready.pop() else { break };
            match start(plan, at, &deps[at], &executed)? {
                Start::Fresh(record) => {
                    settle_fresh(plan, at, record, &mut executed)?;
                    finished += 1;
                    release(at, &dependents, &mut waiting, &mut ready);
                }
                Start::Dirty(invocation, command) => {
                    let package = units[at].package;
                    let p = &plan.read.packages[package];
                    if !quiet && announced.is_empty()
                        && let Some(line) = report.announced
                    {
                        status.line(line);
                    }
                    if !quiet && announced.insert(package) {
                        status.line(&format!("{:>12} {} v{}", "Compiling", p.name, p.version.text));
                    }
                    running_names.push((at, p.name.as_str()));
                    status.show(finished, count, &running_names.iter().map(|(_, name)| *name).collect::<Vec<_>>());
                    executed.compiles.push(invocation.line());
                    let sender = sender.clone();
                    let mut process = invocation.command();
                    std::thread::spawn(move || {
                        let result = process.output();
                        sender.send(Done { at, command, result }).ok();
                    });
                    running += 1;
                }
            }
        }
        if running == 0 {
            break;
        }
        let done = receiver.recv().map_err(|e| format!("a job stopped without reporting: {e}"))?;
        running -= 1;
        running_names.retain(|(at, _)| *at != done.at);
        match settle_ran(plan, &done, &mut executed, &mut status) {
            Ok(()) => {
                finished += 1;
                release(done.at, &dependents, &mut waiting, &mut ready);
            }
            Err(why) => {
                failure.get_or_insert(why);
            }
        }
        status.show(finished, count, &running_names.iter().map(|(_, name)| *name).collect::<Vec<_>>());
    }
    status.clear();
    if let Some(why) = failure {
        return Err(why);
    }
    if finished != count {
        return Err(format!("{} of the build's {count} steps never became ready", count - finished));
    }
    if !quiet && (report.announced.is_none() || !announced.is_empty()) {
        plan.call.line(&format!("{:>12} `{}` profile in {:.2}s", "Finished", plan.read.profile, started.elapsed().as_secs_f64()));
    }
    Ok(executed)
}

fn release(at: usize, dependents: &[Vec<usize>], waiting: &mut [usize], ready: &mut Vec<usize>) {
    for &dependent in &dependents[at] {
        waiting[dependent] -= 1;
        if waiting[dependent] == 0 {
            ready.push(dependent);
        }
    }
}


fn env_now(plan: &Plan, name: &str) -> Option<String> {
    plan.call.var(name).and_then(|value| value.into_string().ok())
}

fn static_part(invocation: &Invocation, deps: &[usize], executed: &Executed) -> String {
    let mut env: Vec<String> = invocation
        .env
        .iter()
        .filter(|(key, _)| key != dylib_path_var() && key != "CARGO" && key != ANSWERING)
        .map(|(key, value)| format!("{key}={}", value.to_string_lossy()))
        .collect();
    env.sort();
    let mut parts = vec![invocation.output_line(), invocation.cwd.display().to_string()];
    parts.extend(env);
    parts.extend(deps.iter().map(|&dep| executed.fingerprints[dep].clone()));
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    hashed(&parts)
}

fn record_path(plan: &Plan, at: usize) -> PathBuf {
    let unit = &plan.units.units[at];
    let name = &plan.read.packages[unit.package].name;
    plan.layout.fingerprints.join(format!("{name}-{}", plan.hashes[at]))
}

fn script_stdout(plan: &Plan, run: usize) -> PathBuf {
    plan.out_dir(run).join("output")
}

fn start(plan: &Plan, at: usize, deps: &[usize], executed: &Executed) -> Result<Start, String> {
    let unit = &plan.units.units[at];
    let invocation = match unit.run {
        true => plan.run_script(at, &executed.outputs)?,
        false => plan.compile(at, &executed.outputs)?,
    };
    let command = static_part(&invocation, deps, executed);
    let present = match unit.run {
        true => script_stdout(plan, at).is_file(),
        false => plan.produced(at).iter().all(|p| p.path.is_file()),
    };
    if present
        && let Some(record) = fresh::load(&record_path(plan, at))
        && fresh::holds(&record, &command, &|name| env_now(plan, name))
    {
        return Ok(Start::Fresh(record));
    }
    if unit.run {
        std::fs::create_dir_all(plan.script_out_dir(at)).map_err(|e| format!("{e}"))?;
    } else {
        let dir = plan.out_dir(at);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(Start::Dirty(invocation, command))
}

fn settle_fresh(plan: &Plan, at: usize, record: Record, executed: &mut Executed) -> Result<(), String> {
    if plan.units.units[at].run {
        let stdout = std::fs::read_to_string(script_stdout(plan, at)).map_err(|e| format!("{e}"))?;
        executed.outputs.insert(at, parsed(plan, at, &stdout)?);
    } else {
        uplift(plan, at)?;
    }
    executed.fingerprints[at] = record.fingerprint;
    Ok(())
}

fn parsed(plan: &Plan, run: usize, stdout: &str) -> Result<script::Output, String> {
    let package = &plan.read.packages[plan.units.units[run].package];
    let bins: Vec<String> = package.targets.iter().filter(|t| t.kind == Kind::Bin).map(|t| t.name.clone()).collect();
    script::parse(stdout, &package.name, &bins, &plan.script_out_dir(run))
}

fn settle_ran(plan: &Plan, done: &Done, executed: &mut Executed, status: &mut Status) -> Result<(), String> {
    let at = done.at;
    let unit = &plan.units.units[at];
    let package = &plan.read.packages[unit.package];
    let label = format!("{} v{}", package.name, package.version.text);
    let out = match &done.result {
        Ok(out) => out,
        Err(e) => return Err(format!("spore could not start the build of {label}: {e}")),
    };
    let stderr = String::from_utf8_lossy(&out.stderr);
    if unit.run {
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            return Err(format!("error: the build script of {label} failed\n{stdout}{stderr}"));
        }
        let output = parsed(plan, at, &stdout)?;
        if package.local {
            for warning in &output.warnings {
                status.line(&format!("warning: {}@{}: {warning}", package.name, package.version.text));
            }
        }
        if let Some(first) = output.errors.first() {
            return Err(format!("error: {}@{}: {first}", package.name, package.version.text));
        }
        std::fs::write(script_stdout(plan, at), &stdout).map_err(|e| format!("{e}"))?;
        let mut inputs: Vec<PathBuf> = output.rerun_if_changed.iter().map(|p| package.root.join(p)).collect();
        if output.rerun_if_changed.is_empty() && output.rerun_if_env_changed.is_empty() && package.local {
            inputs = fresh::files_under(&package.root);
        }
        let record = fresh::recorded(done.command.clone(), inputs, &output.rerun_if_env_changed, &|name| env_now(plan, name));
        fresh::save(&record_path(plan, at), &record)?;
        executed.fingerprints[at] = record.fingerprint;
        executed.outputs.insert(at, output);
    } else {
        if !stderr.is_empty() {
            status.say(&stderr);
        }
        if !out.status.success() {
            return Err(format!("error: {label} did not compile"));
        }
        let invocation_cwd = compile_cwd(plan, at);
        let (files, env) = fresh::dep_info(&plan.dep_info(at), &invocation_cwd)?;
        let record = fresh::recorded(done.command.clone(), files, &env, &|name| env_now(plan, name));
        fresh::save(&record_path(plan, at), &record)?;
        executed.fingerprints[at] = record.fingerprint;
        uplift(plan, at)?;
    }
    executed.ran[at] = true;
    Ok(())
}

fn compile_cwd(plan: &Plan, at: usize) -> PathBuf {
    let unit = &plan.units.units[at];
    let package = &plan.read.packages[unit.package];
    let target = &package.targets[unit.target];
    match package.local && target.src.starts_with(&plan.read.root) {
        true => plan.read.root.clone(),
        false => package.root.clone(),
    }
}

fn uplift(plan: &Plan, at: usize) -> Result<(), String> {
    for produced in plan.produced(at) {
        let Some(to) = &produced.uplifted else { continue };
        linked(&produced.path, to)?;
    }
    Ok(())
}

fn linked(from: &Path, to: &Path) -> Result<(), String> {
    if to.exists() {
        std::fs::remove_file(to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    std::fs::hard_link(from, to).map_err(|e| format!("{}: {e}", to.display()))
}

fn first_line_of_an_announced_build(name: &str, built_before: bool) -> Result<String, String> {
    let dir = std::env::temp_dir().join("spore-announced").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Cargo.toml"), format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").map_err(|e| e.to_string())?;
    let call = crate::call::Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])?;
    let compiler = crate::plain_compiler(&call)?;
    let settings = crate::workspace::Settings { announced: Some("the build is announced"), target_dir: Some(dir.join("target")), ..crate::workspace::Settings::spore(call.clone()) };
    let scope = crate::workspace::Scope::Directory(dir.clone());
    if built_before {
        crate::workspace::build(crate::workspace::Task::Build, &scope, &compiler, &settings)?;
        call.said();
    }
    crate::workspace::build(crate::workspace::Task::Build, &scope, &compiler, &settings)?;
    let said = call.said();
    let first = said.lines().find(|line| *line == "the build is announced" || line.trim_start().starts_with("Compiling"));
    Ok(first.unwrap_or_default().to_string())
}

#[sapling::seed(execute)]
fn an_announced_build_says_its_line_before_it_compiles() -> Result<(), String> {
    let got = first_line_of_an_announced_build("announced_first", false);
    if got == Ok("the build is announced".to_string()) { Ok(()) } else { Err(format!("the first line of a first build announced as \"the build is announced\": got {got:?}")) }
}

#[sapling::breaks(an_announced_build_says_its_line_before_it_compiles)]
fn an_announced_build_with_nothing_to_compile_says_nothing() -> Result<(), String> {
    let got = first_line_of_an_announced_build("announced_again", true);
    if got == Ok("the build is announced".to_string()) { Ok(()) } else { Err(format!("the first line of the same build run a second time: got {got:?}")) }
}

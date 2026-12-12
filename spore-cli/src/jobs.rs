use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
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
    Dirty(Invocation),
}

struct Done {
    at: usize,
    invocation: Invocation,
    result: std::io::Result<Output>,
}

enum Event {
    Metadata(usize),
    Exited(Done),
}

struct Edges {
    on_metadata: Vec<Vec<usize>>,
    on_settled: Vec<Vec<usize>>,
}

struct Progress {
    waiting: Vec<usize>,
    metadata_released: Vec<bool>,
    settled: Vec<bool>,
    ready: BinaryHeap<(usize, Reverse<usize>)>,
}

impl Progress {
    fn free(&mut self, dependents: &[usize], chains: &[usize]) {
        for &dependent in dependents {
            self.waiting[dependent] -= 1;
            if self.waiting[dependent] == 0 {
                self.ready.push((chains[dependent], Reverse(dependent)));
            }
        }
    }

    fn release_metadata(&mut self, at: usize, edges: &Edges, chains: &[usize]) {
        if !std::mem::replace(&mut self.metadata_released[at], true) {
            self.free(&edges.on_metadata[at], chains);
        }
    }

    fn settle(&mut self, at: usize, edges: &Edges, chains: &[usize]) {
        self.settled[at] = true;
        self.release_metadata(at, edges, chains);
        self.free(&edges.on_settled[at], chains);
    }
}

pub struct Report<'a> {
    pub quiet: bool,
    pub announced: Option<&'a str>,
}

struct Status<'a> {
    call: &'a crate::call::Call,
    style: crate::style::Style,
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
        self.call.say(&format!("\r\x1b[2K{}", self.style.progress(finished, count, running, width)));
        self.shown = true;
    }
}

pub fn execute(plan: &Plan, report: Report) -> Result<Executed, String> {
    let quiet = report.quiet;
    let mut status = Status { call: plan.call, style: plan.call.style(), width: if quiet { None } else { plan.call.shell().err_width().progress_max_width() }, shown: false };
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
    let mut edges = Edges { on_metadata: vec![Vec::new(); count], on_settled: vec![Vec::new(); count] };
    for (at, list) in deps.iter().enumerate() {
        for &dep in list {
            match plan.pipelined(at, dep) {
                true => edges.on_metadata[dep].push(at),
                false => edges.on_settled[dep].push(at),
            }
        }
    }
    let chains = chain_lengths(&deps)?;
    let mut progress = Progress {
        waiting: deps.iter().map(Vec::len).collect(),
        metadata_released: vec![false; count],
        settled: vec![false; count],
        ready: (0..count).filter(|&at| deps[at].is_empty()).map(|at| (chains[at], Reverse(at))).collect(),
    };
    let mut executed = Executed {
        compiles: Vec::new(),
        fingerprints: vec![String::new(); count],
        ran: vec![false; count],
        outputs: HashMap::new(),
    };
    let mut announced: HashSet<usize> = HashSet::new();
    let mut finished = 0;
    let mut running = 0;
    let mut exited: Vec<Done> = Vec::new();
    let mut failure: Option<String> = None;
    let tokens = jobserver::Client::new(plan.jobs).map_err(|e| format!("spore could not make its jobserver: {e}"))?;
    let (sender, receiver) = mpsc::channel::<Event>();
    loop {
        while failure.is_none() && running < plan.jobs && (running == 0 || crate::memory::room_for_another()) {
            let Some((_, Reverse(at))) = progress.ready.pop() else { break };
            let deps_settled = deps[at].iter().all(|&dep| progress.settled[dep]);
            match start(plan, at, &deps[at], deps_settled, &executed)? {
                Start::Fresh(record) => {
                    settle_fresh(plan, at, record, &mut executed)?;
                    finished += 1;
                    progress.settle(at, &edges, &chains);
                }
                Start::Dirty(invocation) => {
                    let package = units[at].package;
                    let p = &plan.read.packages[package];
                    if !quiet && announced.is_empty()
                        && let Some(line) = report.announced
                    {
                        status.line(line);
                    }
                    if !quiet && announced.insert(package) {
                        status.line(&status.style.compiling(&p.name, &p.version.text));
                    }
                    running_names.push((at, p.name.as_str()));
                    status.show(finished, count, &running_names.iter().map(|(_, name)| *name).collect::<Vec<_>>());
                    executed.compiles.push(invocation.line());
                    let sender = sender.clone();
                    let mut process = invocation.command();
                    tokens.configure(&mut process);
                    let token = tokens.acquire().map_err(|e| format!("spore could not take a jobserver token: {e}"))?;
                    let reports_artifacts = !units[at].run;
                    std::thread::spawn(move || {
                        let result = ran(process, at, reports_artifacts, &sender);
                        drop(token);
                        sender.send(Event::Exited(Done { at, invocation, result })).ok();
                    });
                    running += 1;
                }
            }
        }
        if running == 0 {
            break;
        }
        let done = match receiver.recv().map_err(|e| format!("a job stopped without reporting: {e}"))? {
            Event::Metadata(at) => {
                progress.release_metadata(at, &edges, &chains);
                continue;
            }
            Event::Exited(done) => done,
        };
        running -= 1;
        running_names.retain(|(at, _)| *at != done.at);
        match succeeded(plan, &done, &mut status) {
            Ok(()) => exited.push(done),
            Err(why) => {
                failure.get_or_insert(why);
            }
        }
        while let Some(next) = exited.iter().position(|done| deps[done.at].iter().all(|&dep| progress.settled[dep])) {
            let done = exited.swap_remove(next);
            let command = static_part(&done.invocation, &deps[done.at], &executed);
            match settle_ran(plan, &done, command, &mut executed, &mut status) {
                Ok(()) => {
                    finished += 1;
                    progress.settle(done.at, &edges, &chains);
                }
                Err(why) => {
                    failure.get_or_insert(why);
                }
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
        let elapsed = started.elapsed().as_secs_f64();
        plan.call.line(&match announced.is_empty() {
            true => status.style.fresh(&plan.read.profile, elapsed),
            false => status.style.finished(&plan.read.profile, elapsed),
        });
    }
    Ok(executed)
}

fn chain_lengths(deps: &[Vec<usize>]) -> Result<Vec<usize>, String> {
    let count = deps.len();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (at, list) in deps.iter().enumerate() {
        for &dep in list {
            dependents[dep].push(at);
        }
    }
    let mut unplaced: Vec<usize> = dependents.iter().map(Vec::len).collect();
    let mut open: Vec<usize> = (0..count).filter(|&at| unplaced[at] == 0).collect();
    let mut chains = vec![0; count];
    let mut placed = 0;
    while let Some(at) = open.pop() {
        placed += 1;
        chains[at] = 1 + dependents[at].iter().map(|&dependent| chains[dependent]).max().unwrap_or(0);
        for &dep in &deps[at] {
            unplaced[dep] -= 1;
            if unplaced[dep] == 0 {
                open.push(dep);
            }
        }
    }
    match placed == count {
        true => Ok(chains),
        false => Err(format!("{} of the build's {count} steps depend on themselves", count - placed)),
    }
}

fn ran(mut process: Command, at: usize, reports_artifacts: bool, sender: &mpsc::Sender<Event>) -> std::io::Result<Output> {
    process.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = process.spawn()?;
    let mut stdout = child.stdout.take().expect("a spawned job's stdout is piped");
    let reading = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let mut said = Vec::new();
    for line in BufReader::new(child.stderr.take().expect("a spawned job's stderr is piped")).split(b'\n') {
        let line = line?;
        match reports_artifacts {
            true => told(&line, at, sender, &mut said),
            false => said_plainly(&line, &mut said),
        }
    }
    let status = child.wait()?;
    let stdout = reading.join().expect("reading a job's stdout does not panic")?;
    Ok(Output { status, stdout, stderr: said })
}

fn said_plainly(line: &[u8], said: &mut Vec<u8>) {
    said.extend_from_slice(line);
    said.push(b'\n');
}

fn told(line: &[u8], at: usize, sender: &mpsc::Sender<Event>, said: &mut Vec<u8>) {
    let Ok(message) = serde_json::from_slice::<serde_json::Value>(line) else { return said_plainly(line, said) };
    let field = |name: &str| message.get(name).and_then(serde_json::Value::as_str);
    match field("$message_type") {
        Some("artifact") => {
            if field("emit") == Some("metadata") {
                sender.send(Event::Metadata(at)).ok();
            }
        }
        Some("diagnostic") => said.extend_from_slice(field("rendered").unwrap_or_default().as_bytes()),
        _ => said_plainly(line, said),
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
    let mut fingerprints: Vec<String> = deps.iter().map(|&dep| executed.fingerprints[dep].clone()).collect();
    fingerprints.sort();
    parts.extend(fingerprints);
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

fn start(plan: &Plan, at: usize, deps: &[usize], deps_settled: bool, executed: &Executed) -> Result<Start, String> {
    let unit = &plan.units.units[at];
    let invocation = match unit.run {
        true => plan.run_script(at, &executed.outputs)?,
        false => plan.compile(at, &executed.outputs)?,
    };
    let present = match unit.run {
        true => script_stdout(plan, at).is_file(),
        false => plan.produced(at).iter().all(|p| p.path.is_file()),
    };
    if deps_settled
        && present
        && let Some(record) = fresh::load(&record_path(plan, at))
        && fresh::holds(&record, &static_part(&invocation, deps, executed), &|name| env_now(plan, name))
    {
        return Ok(Start::Fresh(record));
    }
    if unit.run {
        std::fs::create_dir_all(plan.script_out_dir(at)).map_err(|e| format!("{e}"))?;
    } else {
        let dir = plan.out_dir(at);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    Ok(Start::Dirty(invocation))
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

fn label(plan: &Plan, at: usize) -> String {
    let package = &plan.read.packages[plan.units.units[at].package];
    format!("{} v{}", package.name, package.version.text)
}

fn succeeded(plan: &Plan, done: &Done, status: &mut Status) -> Result<(), String> {
    let at = done.at;
    let out = match &done.result {
        Ok(out) => out,
        Err(e) => return Err(format!("spore could not start the build of {}: {e}", label(plan, at))),
    };
    if plan.units.units[at].run {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.is_empty() {
        status.say(&stderr);
    }
    match out.status.success() {
        true => Ok(()),
        false => Err(format!("error: {} did not compile ({})", label(plan, at), out.status)),
    }
}

fn settle_ran(plan: &Plan, done: &Done, command: String, executed: &mut Executed, status: &mut Status) -> Result<(), String> {
    let at = done.at;
    let unit = &plan.units.units[at];
    let package = &plan.read.packages[unit.package];
    let out = done.result.as_ref().expect("only a job that started is settled");
    if unit.run {
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            return Err(format!("error: the build script of {} failed\n{stdout}{stderr}", label(plan, at)));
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
        let record = fresh::recorded(command, inputs, &output.rerun_if_env_changed, &|name| env_now(plan, name));
        fresh::save(&record_path(plan, at), &record)?;
        executed.fingerprints[at] = record.fingerprint;
        executed.outputs.insert(at, output);
    } else {
        let invocation_cwd = compile_cwd(plan, at);
        let (files, env) = fresh::dep_info(&plan.dep_info(at), &invocation_cwd)?;
        let record = fresh::recorded(command, files, &env, &|name| env_now(plan, name));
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

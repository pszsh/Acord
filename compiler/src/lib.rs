mod diagnostics;
mod output;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod place;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod placing;
mod program;
mod wire;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use placing::{answered, hosted};

use std::collections::HashMap;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub use diagnostics::{compiler_bug, Diagnostic, Level};
pub use output::{Panicked, Shown};
use program::{Program, Toolchain, SOURCE};

const SHOWN: &str = "CORDIAL_SHOWN";
const WATCHED: Duration = Duration::from_millis(5);

/// type an unstated number takes in modules that choose none
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Baseline {
    F64,
    I64,
    Dynamic,
}

impl Baseline {
    fn name(self) -> &'static str {
        match self {
            Baseline::F64 => "f64",
            Baseline::I64 => "i64",
            Baseline::Dynamic => "dynamic",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Unavailable(String),
    Refused(Vec<Diagnostic>),
    Ran(Run),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub shown: Vec<Shown>,
    pub printed: String,
    pub warnings: Vec<Diagnostic>,
    pub panicked: Option<Panicked>,
}

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Server {
    fn started(toolchain: &Toolchain) -> Result<Server, String> {
        let mut child = Command::new(toolchain.driver())
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cordial-driver would not start: {e}"))?;
        let input = child.stdin.take().expect("the driver's input is piped");
        let output = BufReader::new(child.stdout.take().expect("the driver's output is piped"));
        Ok(Server { child, input, output })
    }

    fn compiled(&mut self, call: &wire::Call, program: &Program, source: &str) -> std::io::Result<wire::Reply> {
        let request = wire::request(wire::COMPILE, call, &[(program.source.as_path(), source)]);
        wire::sent(&mut self.input, &request)?;
        wire::reply(&mut self.output)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// a warm compiler and the documents' programs it builds.
pub struct Session {
    toolchain: Toolchain,
    server: Option<Server>,
    programs: HashMap<PathBuf, Program>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    library: Option<place::Library>,
}

fn drained(mut from: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = from.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

impl Session {
    pub fn started() -> Result<Session, String> {
        Ok(Session {
            toolchain: Toolchain::found()?,
            server: None,
            programs: HashMap::new(),
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            library: None,
        })
    }

    fn program(&mut self, folder: &Path, source: &str) -> Result<&Program, String> {
        if !self.programs.contains_key(folder) {
            let program = Program::prepared(&self.toolchain, folder, source)?;
            self.programs.insert(folder.to_path_buf(), program);
        }
        Ok(&self.programs[folder])
    }

    fn compiled(&mut self, folder: &Path, source: &str, call: impl FnOnce(&Program) -> wire::Call) -> Result<wire::Reply, String> {
        if self.server.is_none() {
            self.server = Some(Server::started(&self.toolchain)?);
        }
        self.program(folder, source)?;
        let program = &self.programs[folder];
        let server = self.server.as_mut().expect("the server was just started");
        server.compiled(&call(program), program, source).map_err(|e| {
            self.server = None;
            format!("cordial-driver stopped answering: {e}")
        })
    }

    /// compiles `source` as the program in `folder` and runs it, until `stopped` asks for it to end.
    pub fn outcome(&mut self, folder: &Path, source: &str, baseline: Baseline, stopped: &mut dyn FnMut() -> bool) -> Option<Outcome> {
        let reply = match self.compiled(folder, source, |program| program.call.on_baseline(baseline)) {
            Ok(reply) => reply,
            Err(why) => return Some(Outcome::Unavailable(why)),
        };
        let diagnostics = diagnostics::in_source(&reply.diagnostics, SOURCE);
        if let Some(bug) = compiler_bug(&reply.diagnostics) {
            return Some(Outcome::Unavailable(bug));
        }
        if reply.failed {
            return Some(Outcome::Refused(diagnostics));
        }
        let program = &self.programs[folder];
        let mut child = match Command::new(&program.binary)
            .env(SHOWN, "1")
            .current_dir(&program.folder)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(e) => return Some(Outcome::Unavailable(format!("{} would not start: {e}", program.binary.display()))),
        };
        let stdout = drained(child.stdout.take().expect("the program's output is piped"));
        let stderr = drained(child.stderr.take().expect("the program's errors are piped"));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if stopped() => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                Ok(None) => {}
                Err(e) => return Some(Outcome::Unavailable(format!("the program could not be watched: {e}"))),
            }
        };
        let (shown, printed) = output::framed(&stdout.join().expect("reading output never panics"));
        let stderr = stderr.join().expect("reading output never panics");
        let panicked = (!status.success()).then(|| output::panicked(&stderr, SOURCE));
        let warnings = diagnostics.into_iter().filter(|d| d.level == Level::Warning).collect();
        Some(Outcome::Ran(Run { shown, printed, warnings, panicked }))
    }
}

/// a document's source to compile and run, and where its outcome goes.
pub struct Job {
    pub folder: PathBuf,
    pub source: String,
    pub baseline: Baseline,
    pub answered: Box<dyn FnOnce(Outcome) + Send>,
}

/// the background thread keeping one warm compiler; a newer job for a folder replaces an older one.
#[derive(Clone)]
pub struct Compiler {
    jobs: mpsc::Sender<Job>,
}

fn queued(pending: &mut Vec<Job>, job: Job) {
    pending.retain(|held| held.folder != job.folder);
    pending.push(job);
}

fn served(jobs: mpsc::Receiver<Job>) {
    let mut session = Session::started();
    let mut pending: Vec<Job> = Vec::new();
    loop {
        if pending.is_empty() {
            match jobs.recv() {
                Ok(job) => pending.push(job),
                Err(_) => return,
            }
        }
        while let Ok(job) = jobs.try_recv() {
            queued(&mut pending, job);
        }
        let job = pending.remove(0);
        let session = match &mut session {
            Ok(session) => session,
            Err(why) => {
                (job.answered)(Outcome::Unavailable(why.clone()));
                continue;
            }
        };
        let mut stopped = || match jobs.recv_timeout(WATCHED) {
            Ok(newer) => {
                let replaces = newer.folder == job.folder;
                queued(&mut pending, newer);
                replaces
            }
            Err(_) => false,
        };
        if let Some(outcome) = session.outcome(&job.folder, &job.source, job.baseline, &mut stopped) {
            (job.answered)(outcome);
        }
    }
}

impl Compiler {
    pub fn started() -> Compiler {
        let (jobs, taken) = mpsc::channel();
        std::thread::Builder::new()
            .name("compiler".into())
            .spawn(move || served(taken))
            .expect("the compiler thread starts");
        Compiler { jobs }
    }

    pub fn send(&self, job: Job) {
        self.jobs.send(job).expect("the compiler thread outlives its handles");
    }
}

/// the `/=` values a program shows, each as `line: value`, or what stopped it.
pub fn evaluated(folder: &str, source: &str) -> Result<Vec<String>, String> {
    let mut session = Session::started()?;
    let mut stopped = || {
        std::thread::sleep(WATCHED);
        false
    };
    match session.outcome(Path::new(folder), source, Baseline::F64, &mut stopped) {
        Some(Outcome::Ran(Run { shown, panicked: None, .. })) => {
            Ok(shown.into_iter().map(|shown| format!("{}: {}", shown.line, shown.text)).collect())
        }
        Some(Outcome::Ran(Run { panicked: Some(panicked), .. })) => Err(format!("panicked: {}", panicked.message)),
        Some(Outcome::Refused(diagnostics)) => {
            Err(diagnostics.iter().map(|d| format!("{}: {}", d.line, d.message)).collect::<Vec<_>>().join("\n"))
        }
        Some(Outcome::Unavailable(why)) => Err(why),
        None => Err("the program was stopped".to_string()),
    }
}

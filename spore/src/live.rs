use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::agent::{Placement, Running};
use crate::session::{Rebuild, Session};
use crate::source;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    Patched(Placement),
    Restarted { because: String },
    Refused { because: String },
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Unchanged => write!(f, "unchanged"),
            Outcome::Patched(_) => write!(f, "patched"),
            Outcome::Restarted { .. } => write!(f, "restarted"),
            Outcome::Refused { .. } => write!(f, "refused"),
        }
    }
}

type Launch = Box<dyn Fn(&Path) -> Command>;

pub struct Live {
    manifest: PathBuf,
    target: Option<PathBuf>,
    program: String,
    launch: Launch,
    session: Session,
    running: Running,
    held: BTreeMap<PathBuf, String>,
    buffers: BTreeMap<PathBuf, String>,
    behind: bool,
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn held(session: &Session) -> Result<BTreeMap<PathBuf, String>, String> {
    session.sources().map(|path| Ok((path.to_path_buf(), read(path)?))).collect()
}

fn launched(session: &Session, program: &str, launch: &Launch) -> Result<Running, String> {
    session.launched(launch(session.program(program)?))
}

impl Live {
    pub fn launched(manifest: &Path, target: Option<&Path>, program: &str, launch: impl Fn(&Path) -> Command + 'static) -> Result<Live, String> {
        let launch: Launch = Box::new(launch);
        let session = Session::open(manifest, target)?;
        let running = launched(&session, program, &launch)?;
        let held = held(&session)?;
        Ok(Live {
            manifest: manifest.to_path_buf(),
            target: target.map(Path::to_path_buf),
            program: program.to_owned(),
            launch,
            session,
            running,
            held,
            buffers: BTreeMap::new(),
            behind: false,
        })
    }

    pub fn sources(&self) -> impl Iterator<Item = &Path> {
        self.held.keys().map(PathBuf::as_path)
    }

    pub fn running(&mut self) -> &mut Running {
        &mut self.running
    }

    pub fn written(&mut self, path: &Path) -> Result<Outcome, String> {
        let text = read(path)?;
        self.edited(path, text)
    }

    pub fn edited(&mut self, path: &Path, text: String) -> Result<Outcome, String> {
        let path = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let before = self.held.get(&path).ok_or_else(|| format!("{} is not a source of this program", path.display()))?;
        if *self.buffers.get(&path).unwrap_or(before) == text {
            return Ok(Outcome::Unchanged);
        }
        self.buffers.insert(path.clone(), text.clone());
        if !source::parses(&text) {
            return Ok(Outcome::Refused { because: format!("{} does not parse", path.display()) });
        }
        if self.behind {
            return self.rebuilt(vec![path], "an earlier change is still waiting to be built".to_string());
        }
        match source::reach(before, &text) {
            Ok(places) => self.patched(path, text, &places),
            Err(because) => self.rebuilt(vec![path], because),
        }
    }

    fn patched(&mut self, path: PathBuf, text: String, places: &[Range<usize>]) -> Result<Outcome, String> {
        let compiled = self.session.patch(&path, text.clone(), places)?;
        if !compiled.succeeded {
            return Ok(Outcome::Refused { because: compiled.failed(format!("{} does not compile", path.display())) });
        }
        if !compiled.missing.is_empty() {
            return self.rebuilt(vec![path], format!("the patch found nothing at {}", compiled.missing.join(", ")));
        }
        let placed = self.running.place(&compiled.objects, &self.session.libraries(&path)?);
        for object in &compiled.objects {
            std::fs::remove_file(object).map_err(|e| format!("{}: {e}", object.display()))?;
        }
        match placed {
            Ok(placement) => {
                self.held.insert(path, text);
                Ok(Outcome::Patched(placement))
            }
            Err(because) => self.rebuilt(vec![path], because),
        }
    }

    fn rebuilt(&mut self, changed: Vec<PathBuf>, because: String) -> Result<Outcome, String> {
        self.behind = true;
        match self.session.rebuilt(&self.buffers, &changed)? {
            Rebuild::Built => self.relaunched(because),
            Rebuild::Refused(failed) => Ok(Outcome::Refused { because: failed }),
            Rebuild::Cargo(why) => self.reopened(format!("{because}, and {why}")),
        }
    }

    fn reopened(&mut self, because: String) -> Result<Outcome, String> {
        let mut session = match Session::open(&self.manifest, self.target.as_deref()) {
            Ok(session) => session,
            Err(built) => return Ok(Outcome::Refused { because: format!("{because}, and cargo's build failed: {built}") }),
        };
        let mut unsaved = BTreeMap::new();
        for (path, text) in std::mem::take(&mut self.buffers) {
            if read(&path)? != text {
                unsaved.insert(path, text);
            }
        }
        let changed: Vec<PathBuf> = unsaved.keys().cloned().collect();
        self.buffers = unsaved;
        if !changed.is_empty() {
            match session.rebuilt(&self.buffers, &changed)? {
                Rebuild::Built => {}
                Rebuild::Refused(failed) => return Ok(Outcome::Refused { because: failed }),
                Rebuild::Cargo(why) => return Ok(Outcome::Refused { because: format!("{because}, and the unsaved text of {why}") }),
            }
        }
        self.session = session;
        self.relaunched(because)
    }

    fn relaunched(&mut self, because: String) -> Result<Outcome, String> {
        self.running.stop();
        self.running = launched(&self.session, &self.program, &self.launch)?;
        self.held = held(&self.session)?;
        self.held.extend(self.buffers.iter().map(|(path, text)| (path.clone(), text.clone())));
        self.behind = false;
        Ok(Outcome::Restarted { because })
    }
}

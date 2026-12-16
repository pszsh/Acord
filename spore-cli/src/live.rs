use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use spore::{Listening, Live, Outcome};

use crate::call::Call;
use crate::workspace::Runnable;

const LOOKING: Duration = Duration::from_millis(200);

enum Change {
    Saved(PathBuf),
    Offered { path: PathBuf, text: String },
    Failed(String),
}

fn watched(live: &Live, watcher: &mut impl Watcher, folders: &mut BTreeSet<PathBuf>) -> Result<(), String> {
    for folder in live.sources().filter_map(Path::parent) {
        if folders.insert(folder.to_path_buf()) {
            watcher.watch(folder, RecursiveMode::NonRecursive).map_err(|e| format!("spore could not watch {}: {e}", folder.display()))?;
        }
    }
    Ok(())
}

fn shown(outcome: &Outcome, path: &Path, call: &Call) {
    let style = call.style();
    match outcome {
        Outcome::Unchanged => {}
        Outcome::Patched(placement) => {
            call.line(&style.line("Patched", &format!("{} ({} functions)", path.display(), placement.replaced)))
        }
        Outcome::Restarted { because } => call.line(&style.line("Restarted", because)),
        Outcome::Refused { because } => call.line(&style.line("Refused", because)),
    }
}

fn newest(first: Change, receiver: &Receiver<Change>) -> Result<BTreeMap<PathBuf, Option<String>>, String> {
    let mut newest = BTreeMap::new();
    for change in std::iter::once(first).chain(receiver.try_iter()) {
        match change {
            Change::Saved(path) => newest.insert(path, None),
            Change::Offered { path, text } => newest.insert(path, Some(text)),
            Change::Failed(because) => return Err(because),
        };
    }
    Ok(newest)
}

pub fn run(runnable: Runnable, program_args: &[String], call: &Call) -> Result<u8, String> {
    let args = program_args.to_vec();
    let added = call.added.clone();
    let mut live = Live::launched(&runnable.manifest, Some(&runnable.target_dir), &runnable.program, move |program| {
        let mut command = Command::new(program);
        command.args(&args).envs(added.iter().map(|(name, value)| (name, value)));
        command
    })?;
    let (sender, receiver) = mpsc::channel();
    let saved = sender.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let changes = match event {
            Ok(event) => event.paths.into_iter().map(Change::Saved).collect(),
            Err(e) => vec![Change::Failed(format!("spore stopped watching the workspace: {e}"))],
        };
        for change in changes {
            let _ = saved.send(change);
        }
    })
    .map_err(|e| format!("spore could not watch the workspace: {e}"))?;
    let _listening = Listening::open(move |offer| {
        let change = match offer {
            Ok(offer) => Change::Offered { path: offer.path, text: offer.text },
            Err(because) => Change::Failed(because),
        };
        let _ = sender.send(change);
    })?;
    let mut folders = BTreeSet::new();
    watched(&live, &mut watcher, &mut folders)?;
    loop {
        if let Some(status) = live.running().child().try_wait().map_err(|e| format!("spore lost the program: {e}"))? {
            return Ok(status.code().map_or(1, |code| code as u8));
        }
        let first = match receiver.recv_timeout(LOOKING) {
            Ok(change) => change,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("spore stopped watching the workspace".to_string()),
        };
        for (path, text) in newest(first, &receiver)? {
            let Ok(path) = std::fs::canonicalize(&path) else { continue };
            if !live.sources().any(|source| source == path) {
                continue;
            }
            let outcome = match text {
                Some(text) => live.edited(&path, text)?,
                None => live.written(&path)?,
            };
            shown(&outcome, &path, call);
            if let Outcome::Restarted { .. } = outcome {
                watched(&live, &mut watcher, &mut folders)?;
            }
        }
    }
}

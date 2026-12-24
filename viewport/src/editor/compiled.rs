use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

use acord_compiler::{Baseline, Compiler, Job, Level, Outcome, Run};

use super::types::{Anchor, InlineResult, LineDiagnostic, ResultKind, ERROR_PREFIX, RESULT_PREFIX};
use crate::selection::BlockId;

static EDITORS: AtomicUsize = AtomicUsize::new(0);

/// an editor's line to the process's compiler: what it last sent for each program and what came back.
pub(super) struct Compiled {
    compiler: Compiler,
    wake: Arc<dyn Fn() + Send + Sync>,
    arrived: mpsc::Receiver<(PathBuf, String, Outcome)>,
    answers: mpsc::Sender<(PathBuf, String, Outcome)>,
    sent: HashMap<PathBuf, (Baseline, String)>,
    pending: std::collections::HashSet<PathBuf>,
    outcomes: HashMap<PathBuf, Outcome>,
    folder: PathBuf,
}

impl Compiled {
    pub(super) fn new(compiler: Compiler, wake: Arc<dyn Fn() + Send + Sync>) -> Compiled {
        let editor = EDITORS.fetch_add(1, Ordering::Relaxed);
        let (answers, arrived) = mpsc::channel();
        let folder = acord_core::persist::acord_dir().join("compiled").join(editor.to_string());
        Compiled {
            compiler,
            wake,
            arrived,
            answers,
            sent: HashMap::new(),
            pending: Default::default(),
            outcomes: HashMap::new(),
            folder,
        }
    }

    fn program(&self, module: &str) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        module.hash(&mut hasher);
        self.folder.join(format!("{:016x}", hasher.finish()))
    }

    /// sends `code` unless it is what the program last compiled, and answers with the latest outcome.
    pub(super) fn outcome(&mut self, module: &str, code: &str, baseline: Baseline) -> Option<&Outcome> {
        let folder = self.program(module);
        let sending = (baseline, code.to_string());
        if self.sent.get(&folder) != Some(&sending) {
            self.sent.insert(folder.clone(), sending);
            self.pending.insert(folder.clone());
            let answers = self.answers.clone();
            let wake = self.wake.clone();
            let (answered_folder, answered_code) = (folder.clone(), code.to_string());
            self.compiler.send(Job {
                folder: folder.clone(),
                source: code.to_string(),
                baseline,
                answered: Box::new(move |outcome| {
                    if answers.send((answered_folder, answered_code, outcome)).is_ok() {
                        wake();
                    }
                }),
            });
        }
        self.outcomes.get(&folder)
    }

    /// takes the outcomes that have arrived; false when none has.
    pub(super) fn received(&mut self) -> bool {
        let mut any = false;
        while let Ok((folder, code, outcome)) = self.arrived.try_recv() {
            if self.sent.get(&folder).is_some_and(|(_, sent)| *sent == code) {
                self.pending.remove(&folder);
                self.outcomes.insert(folder, outcome);
                any = true;
            }
        }
        any
    }
}

fn byte_column(line: &str, column: usize) -> usize {
    line.char_indices().nth(column.saturating_sub(1)).map_or(line.len(), |(at, _)| at)
}

fn result(anchor: Anchor, text: String, kind: ResultKind) -> InlineResult {
    InlineResult { anchor, text, source: None, kind, page: None }
}

impl super::EditorState {
    /// baseline for modules that choose none, dynamic unless set
    pub fn set_baseline(&mut self, baseline: Baseline) {
        self.baseline = baseline;
    }

    pub fn start_compiler(&mut self, compiler: Compiler, wake: impl Fn() + Send + Sync + 'static) {
        self.compiled = Some(Compiled::new(compiler, Arc::new(wake)));
    }

    pub fn compiled_arrived(&mut self) {
        let arrived = self.compiled.as_mut().is_some_and(Compiled::received);
        if arrived && self.render_mode == super::RenderMode::Live {
            self.run_eval();
            if !self.kinds_asked.is_empty() {
                self.run_eval();
            }
        }
    }

    /// places the outcome of the module's code by line; `code` has the module's lines, prose blanked.
    pub(super) fn place_compiled(&mut self, module: &str, code: &str, boundaries: &[(usize, BlockId)]) {
        let Some(compiled) = self.compiled.as_mut() else { return };
        let Some(outcome) = compiled.outcome(module, code, self.baseline).cloned() else { return };
        let lines: Vec<&str> = code.lines().collect();
        let at = |line: usize| Self::map_line_to_anchor(boundaries, line.saturating_sub(1));
        match outcome {
            Outcome::Unavailable(why) => {
                let first = lines.iter().position(|line| line.trim_start().starts_with("/=")).unwrap_or(0);
                self.eval_results.push(result(at(first + 1), format!("{ERROR_PREFIX}{why}"), ResultKind::Error));
            }
            Outcome::Refused(diagnostics) => {
                for diagnostic in diagnostics.iter().filter(|d| d.level == Level::Error) {
                    if let Some(asked) = super::kinded::wanted_from(&diagnostic.message)
                        && !self.kinds_asked.contains(&asked)
                    {
                        self.kinds_asked.push(asked);
                    }
                    let anchor = at(diagnostic.line);
                    let text = lines.get(diagnostic.line.saturating_sub(1)).copied().unwrap_or("");
                    self.diagnostics.push(LineDiagnostic {
                        block_id: anchor.block_id,
                        line: anchor.after_line,
                        col_start: byte_column(text, diagnostic.column_start),
                        col_end: byte_column(text, diagnostic.column_end),
                        message: diagnostic.message.clone(),
                        label: diagnostic.label.clone(),
                    });
                    let told = match self.expanded_errors.contains(&(anchor.block_id, anchor.after_line)) {
                        true => &diagnostic.rendered,
                        false => &diagnostic.message,
                    };
                    self.eval_results.push(result(anchor, format!("{ERROR_PREFIX}{}", told.trim_end()), ResultKind::Error));
                }
            }
            Outcome::Ran(Run { shown, panicked, .. }) => {
                let mut by_line: Vec<(usize, Vec<String>)> = Vec::new();
                for value in shown {
                    match by_line.iter_mut().find(|(line, _)| *line == value.line) {
                        Some((_, values)) => values.push(value.text),
                        None => by_line.push((value.line, vec![value.text])),
                    }
                }
                for (line, values) in by_line {
                    self.eval_results.push(result(at(line), format!("{RESULT_PREFIX}{}", values.join(", ")), ResultKind::Value));
                }
                if let Some(panicked) = panicked {
                    let anchor = at(panicked.line.unwrap_or(1));
                    self.eval_results.push(result(anchor, format!("{ERROR_PREFIX}{}", panicked.message), ResultKind::Error));
                }
            }
        }
    }
}

/// the results an editor places for `document` once its code is compiled and run.
pub fn placed(document: &str) -> Result<Vec<String>, String> {
    let (wake, woken) = mpsc::channel();
    let mut editor = super::EditorState::new();
    editor.load_doc(document, None);
    editor.start_compiler(Compiler::started(), move || {
        let _ = wake.send(());
    });
    editor.run_eval();
    while editor.compiled.as_ref().is_some_and(|compiled| !compiled.pending.is_empty()) {
        woken.recv_timeout(std::time::Duration::from_secs(120)).map_err(|e| format!("no outcome arrived: {e}"))?;
        editor.compiled_arrived();
    }
    Ok(editor.eval_results.iter().map(|result| result.text.clone()).collect())
}

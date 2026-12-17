use std::cell::RefCell;
use std::path::Path;

use acord_core::eval::DocumentResult;
use acord_core::interp::Interpreter;

pub use acord_compile::{check_facts, Decomposer, DocumentLayer};

pub fn run_cord(interp: &mut Interpreter, text: &str, crates: &Path) -> Result<DocumentResult, String> {
    let source = acord_core::doc::cordial_source_with(text, |line| interp.classify_line(line));
    let shim = match interp.parse_program_for_compile(&source) {
        Ok(mut stmts) => {
            stmts.extend(evaluated_stmts(interp, text));
            crate::crates::shim(crates, &stmts)?
        }
        Err(_) => None,
    };
    acord_compile::run_with_shim(interp, text, shim.as_ref())
}

fn evaluated_stmts(interp: &Interpreter, text: &str) -> Vec<acord_core::interp::Stmt> {
    text.lines()
        .filter_map(|line| line.trim_start().strip_prefix("/="))
        .map(|body| body.trim_start_matches(['|', '\\']).trim())
        .filter(|body| !body.is_empty())
        .filter_map(|body| interp.parse_program_for_compile(body).ok())
        .flatten()
        .collect()
}

pub struct Jit {
    finished: Box<dyn Fn()>,
    pending: RefCell<Option<DocumentLayer>>,
    released: RefCell<Option<DocumentLayer>>,
    outcome: RefCell<Option<Result<usize, String>>>,
}

fn same(a: &RefCell<Option<DocumentLayer>>, layer: &DocumentLayer) -> bool {
    a.borrow().as_ref().is_some_and(|held| held.key() == layer.key())
}

impl Jit {
    pub fn started(finished: impl Fn() + Send + 'static) -> Jit {
        Jit { finished: Box::new(finished), pending: RefCell::new(None), released: RefCell::new(None), outcome: RefCell::new(None) }
    }

    pub fn learned(&self, layer: &DocumentLayer) {
        if same(&self.pending, layer) || (self.pending.borrow().is_none() && same(&self.released, layer)) {
            return;
        }
        *self.pending.borrow_mut() = Some(layer.clone());
        (self.finished)();
    }

    pub fn release(&self) {
        if let Some(layer) = self.pending.borrow_mut().take() {
            *self.released.borrow_mut() = Some(layer);
            *self.outcome.borrow_mut() = None;
        }
    }

    pub fn attached(&self, interp: &mut Interpreter) {
        let Some(layer) = self.released.borrow().clone() else { return };
        let compiled = layer.compiled(interp);
        *self.outcome.borrow_mut() = Some(compiled.as_ref().map(|built| built.compiled_count()).map_err(Clone::clone));
        if let Ok(built) = compiled {
            interp.set_compiled_dispatch(built);
        }
    }

    pub fn status(&self) -> Option<String> {
        if self.pending.borrow().is_some() {
            return Some("Compiling".to_string());
        }
        Some(match self.outcome.borrow().as_ref()? {
            Err(problem) => format!("Not compiled: {}", problem.lines().next().unwrap_or_default()),
            Ok(1) => "Compiled 1 function".to_string(),
            Ok(count) => format!("Compiled {count} functions"),
        })
    }
}

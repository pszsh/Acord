use std::cell::RefCell;

use acord_compile::DocumentLayer;
use acord_core::interp::Interpreter;

pub(crate) struct Jit {
    finished: Box<dyn Fn()>,
    pending: RefCell<Option<DocumentLayer>>,
    released: RefCell<Option<DocumentLayer>>,
    outcome: RefCell<Option<Result<usize, String>>>,
}

fn same(a: &RefCell<Option<DocumentLayer>>, layer: &DocumentLayer) -> bool {
    a.borrow().as_ref().is_some_and(|held| held.key() == layer.key())
}

impl Jit {
    pub(crate) fn started(finished: impl Fn() + Send + 'static) -> Jit {
        Jit { finished: Box::new(finished), pending: RefCell::new(None), released: RefCell::new(None), outcome: RefCell::new(None) }
    }

    pub(crate) fn learned(&self, layer: &DocumentLayer) {
        if same(&self.pending, layer) || (self.pending.borrow().is_none() && same(&self.released, layer)) {
            return;
        }
        *self.pending.borrow_mut() = Some(layer.clone());
        (self.finished)();
    }

    pub(crate) fn release(&self) {
        if let Some(layer) = self.pending.borrow_mut().take() {
            *self.released.borrow_mut() = Some(layer);
            *self.outcome.borrow_mut() = None;
        }
    }

    pub(crate) fn attached(&self, interp: &mut Interpreter) {
        let Some(layer) = self.released.borrow().clone() else { return };
        let compiled = layer.compiled(interp);
        *self.outcome.borrow_mut() = Some(compiled.as_ref().map(|built| built.compiled_count()).map_err(Clone::clone));
        if let Ok(built) = compiled {
            interp.set_compiled_dispatch(built);
        }
    }

    pub(crate) fn status(&self) -> Option<String> {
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

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn offered(path: std::path::PathBuf, text: String) {
    std::thread::spawn(move || {
        if let Err(why) = spore::offered(&path, &text) {
            eprintln!("acord: {why}");
        }
    });
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub fn offered(_path: std::path::PathBuf, _text: String) {}

pub fn jitted(document: &str, woken: bool) -> String {
    let (wake, waking) = std::sync::mpsc::channel();
    let mut editor = super::EditorState::new();
    editor.load_doc(document);
    editor.start_jit(move || {
        let _ = wake.send(());
    });
    editor.maybe_trigger_compile();
    editor.run_eval();
    let asked = waking.try_recv().is_ok();
    if woken && asked {
        editor.compiled_arrived();
    }
    let jit = editor.jit.as_ref().expect("the JIT was just started");
    let shown: Vec<&str> = editor.eval_results.iter().map(|result| result.text.as_str()).collect();
    format!("{} {}", shown.join(", "), jit.status().unwrap_or_else(|| "nothing to compile".to_string()))
}

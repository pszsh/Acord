use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use acord_core::interp::{definition_fingerprints, parse_program, Interpreter};

use super::engine::{Decomposer, LoadedShim};

#[derive(Clone, PartialEq, Eq)]
struct ShimRef {
    path: PathBuf,
    mangled: Vec<String>,
}

#[derive(Clone)]
pub struct DocumentLayer {
    source: Arc<str>,
    shim: Option<ShimRef>,
    key: u64,
}

struct Prepared {
    key: u64,
    jit: Rc<Decomposer>,
    fingerprints: std::collections::HashMap<String, u64>,
    crate_layer: Option<super::foreign_hook::CrateLayer>,
}

thread_local! {
    static PREPARED: RefCell<Option<Prepared>> = const { RefCell::new(None) };
}

fn layer_key(source: &str, shim: Option<&ShimRef>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    if let Some(s) = shim {
        s.path.hash(&mut h);
        s.mangled.hash(&mut h);
    }
    h.finish()
}

impl DocumentLayer {
    pub fn new(source: &str, shim: Option<&LoadedShim>) -> Self {
        let shim = shim.map(|s| ShimRef {
            path: s.path().to_path_buf(),
            mangled: s.mangled(),
        });
        let key = layer_key(source, shim.as_ref());
        DocumentLayer {
            source: Arc::from(source),
            shim,
            key,
        }
    }

    pub fn apply(&self, interp: &mut Interpreter) -> Result<(), String> {
        PREPARED.with(|slot| {
            let mut slot = slot.borrow_mut();
            let stale = slot.as_ref().is_none_or(|p| p.key != self.key);
            if stale {
                *slot = Some(self.prepare()?);
            }
            let prepared = slot.as_ref().expect("prepared above");
            if let Some(layer) = &prepared.crate_layer {
                layer.apply(interp);
            }
            prepared.jit.set_current(prepared.fingerprints.clone());
            interp.set_compiled_dispatch(prepared.jit.clone());
            Ok(())
        })
    }

    fn prepare(&self) -> Result<Prepared, String> {
        let stmts = parse_program(&self.source).map_err(|e| e.to_string())?;
        let fingerprints = definition_fingerprints(&stmts);
        let (jit, crate_layer) = match &self.shim {
            Some(shim) => {
                let loaded = LoadedShim::load(&shim.path, &shim.mangled)?;
                let layer = loaded.layer();
                let jit = Decomposer::build_with_shim(&self.source, &loaded)?;
                (jit, Some(layer))
            }
            None => (Decomposer::build(&self.source)?, None),
        };
        Ok(Prepared {
            key: self.key,
            jit: Rc::new(jit),
            fingerprints,
            crate_layer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::Value;

    #[test]
    fn the_layer_is_send_and_clone() {
        fn require<T: Send + Clone>() {}
        require::<DocumentLayer>();
    }

    #[test]
    fn an_equipped_interpreter_answers_the_same_as_a_bare_one() {
        let src = "fn sq(x) {\n    return x * x\n}\n";

        let mut bare = Interpreter::new();
        bare.exec(src).unwrap();
        let interpreted = bare.eval("sq(7)").unwrap();

        let layer = DocumentLayer::new(src, None);
        let mut equipped = Interpreter::new();
        equipped.exec(src).unwrap();
        layer.apply(&mut equipped).expect("layer applies");
        let compiled = equipped.eval("sq(7)").unwrap();

        assert_eq!(interpreted.display(), compiled.display(), "{interpreted:?} vs {compiled:?}");
        assert!(matches!(compiled, Value::Number(n) if (n - 49.0).abs() < 1e-9));
    }

    #[test]
    fn a_worker_thread_equips_its_own_interpreter() {
        let src = "fn tri(n) {\n    return n * (n + 1) / 2\n}\n";
        let layer = DocumentLayer::new(src, None);

        let moved = layer.clone();
        let on_worker = std::thread::spawn(move || {
            let mut i = Interpreter::new();
            i.exec("fn tri(n) {\n    return n * (n + 1) / 2\n}\n").unwrap();
            moved.apply(&mut i).expect("layer applies on a worker");
            match i.eval("tri(10)").unwrap() {
                Value::Number(n) => n,
                other => panic!("tri(10) = {other:?}"),
            }
        })
        .join()
        .expect("worker thread");

        assert!((on_worker - 55.0).abs() < 1e-9, "tri(10) = {on_worker}");
    }
}

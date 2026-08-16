use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use acord_core::interp::{definition_fingerprints, Interpreter};

use super::engine::{Decomposer, LoadedShim};
use super::foreign_hook::{CrateLayer, FOREIGN_HOOK_NAME};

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

struct Compiled {
    jit: Rc<Decomposer>,
    fingerprints: HashMap<String, u64>,
}

struct Prepared {
    key: u64,
    hooks: Vec<String>,
    crate_layer: Option<CrateLayer>,
    compiled: Result<Compiled, String>,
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

fn host_hooks(interp: &Interpreter) -> Vec<String> {
    interp
        .hooks_snapshot()
        .iter()
        .map(|h| h.name().to_string())
        .filter(|n| n != FOREIGN_HOOK_NAME)
        .collect()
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
        let hooks = host_hooks(interp);
        PREPARED.with(|slot| {
            let mut slot = slot.borrow_mut();
            let stale = slot.as_ref().is_none_or(|p| p.key != self.key || p.hooks != hooks);
            if stale {
                *slot = Some(self.prepare(interp, hooks)?);
            }
            let prepared = slot.as_ref().expect("prepared above");
            if let Some(layer) = &prepared.crate_layer {
                layer.apply(interp);
            }
            let compiled = prepared.compiled.as_ref().map_err(|e| e.clone())?;
            compiled.jit.set_current(compiled.fingerprints.clone());
            interp.set_compiled_dispatch(compiled.jit.clone());
            Ok(())
        })
    }

    fn prepare(&self, interp: &Interpreter, hooks: Vec<String>) -> Result<Prepared, String> {
        let stmts = interp
            .parse_program_for_compile(&self.source)
            .map_err(|e| e.to_string())?;
        let fingerprints = definition_fingerprints(&stmts);
        let (crate_layer, jit) = match &self.shim {
            Some(shim) => {
                let loaded = LoadedShim::load(&shim.path, &shim.mangled)?;
                let layer = loaded.layer();
                let jit = Decomposer::build_with_shim(stmts, &loaded);
                (Some(layer), jit)
            }
            None => (None, Decomposer::build(stmts)),
        };
        Ok(Prepared {
            key: self.key,
            hooks,
            crate_layer,
            compiled: jit.map(|jit| Compiled { jit: Rc::new(jit), fingerprints }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use acord_core::interp::{
        parse_program, CompiledDispatch, InterpreterHook, Token, TokenKind, Value,
    };
    use std::cell::Cell;

    struct DeclHook;

    impl InterpreterHook for DeclHook {
        fn name(&self) -> &str {
            "decl_test"
        }

        fn rewrite_tokens(&self, toks: &mut Vec<Token>) {
            let mut out: Vec<Token> = Vec::with_capacity(toks.len());
            let mut i = 0;
            while i < toks.len() {
                let declares = matches!(
                    (
                        &toks[i].kind,
                        toks.get(i + 1).map(|t| &t.kind),
                        toks.get(i + 2).map(|t| &t.kind),
                    ),
                    (TokenKind::Ident(_), Some(TokenKind::Colon), Some(TokenKind::Ident(_)))
                );
                if declares {
                    out.push(Token::synthetic(TokenKind::Let));
                    out.push(toks[i].clone());
                    out.push(Token::synthetic(TokenKind::Eq));
                    out.push(Token::synthetic(TokenKind::Number(0.0)));
                    i += 3;
                    continue;
                }
                out.push(toks[i].clone());
                i += 1;
            }
            *toks = out;
        }
    }

    const DECLARED: &str = "mag: Block\nfn sq(x) {\n    return x * x\n}\n";

    fn hooked() -> Interpreter {
        let mut i = Interpreter::new();
        i.register_hook(Rc::new(DeclHook)).expect("hook registers");
        i
    }

    fn prepared_jit() -> Rc<Decomposer> {
        PREPARED.with(|slot| {
            let slot = slot.borrow();
            let prepared = slot.as_ref().expect("a layer was prepared on this thread");
            prepared.compiled.as_ref().expect("the document's jit built").jit.clone()
        })
    }

    struct Counted {
        inner: Rc<Decomposer>,
        served: Rc<Cell<u32>>,
    }

    impl CompiledDispatch for Counted {
        fn call(&self, name: &str, args: &[Value]) -> Option<Value> {
            let answer = self.inner.call(name, args);
            if answer.is_some() {
                self.served.set(self.served.get() + 1);
            }
            answer
        }
    }

    fn count_dispatch(interp: &mut Interpreter, jit: Rc<Decomposer>) -> Rc<Cell<u32>> {
        let served = Rc::new(Cell::new(0));
        interp.set_compiled_dispatch(Rc::new(Counted { inner: jit, served: served.clone() }));
        served
    }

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

    #[test]
    fn the_base_language_cannot_parse_a_hook_extended_document() {
        let e = parse_program(DECLARED).expect_err("base parser has no decl syntax");
        assert!(e.message.contains("Colon"), "{}", e.message);
    }

    #[test]
    fn a_hook_extended_document_is_parsed_with_the_hosts_hooks() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut interp = hooked();
        interp.exec(DECLARED).expect("hooked interpreter runs the document");
        layer.apply(&mut interp).expect("layer applies to a hook-extended document");
        assert_eq!(interp.eval("sq(9)").unwrap().display(), "81");
    }

    #[test]
    fn the_jit_compiles_a_function_out_of_a_hook_extended_document() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut interp = hooked();
        interp.exec(DECLARED).unwrap();
        layer.apply(&mut interp).expect("layer applies");

        let jit = prepared_jit();
        let native = jit.call("sq", &[Value::Number(9.0)]);
        assert!(
            matches!(native, Some(Value::Number(n)) if (n - 81.0).abs() < 1e-9),
            "the document's own jit declined sq(9): {native:?}"
        );
    }

    #[test]
    fn the_interpreter_serves_a_hook_extended_document_from_its_jit() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut interp = hooked();
        interp.exec(DECLARED).unwrap();
        layer.apply(&mut interp).expect("layer applies");

        let served = count_dispatch(&mut interp, prepared_jit());
        assert_eq!(interp.eval("sq(9)").unwrap().display(), "81");
        assert_eq!(served.get(), 1, "sq(9) was interpreted, not dispatched");
        assert_eq!(interp.eval("sq(11)").unwrap().display(), "121");
        assert_eq!(served.get(), 2, "the second call left the compiled path");
    }

    #[test]
    fn a_declining_jit_leaves_the_answer_to_the_interpreter() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut interp = hooked();
        interp.exec(DECLARED).unwrap();
        layer.apply(&mut interp).expect("layer applies");

        let jit = prepared_jit();
        jit.set_current(HashMap::new());
        let served = count_dispatch(&mut interp, jit);

        assert_eq!(interp.eval("sq(9)").unwrap().display(), "81");
        assert_eq!(served.get(), 0, "the jit answered a call it had no fingerprint for");
    }

    #[test]
    fn a_hook_extended_document_compiles_the_same_answers_on_a_worker() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut here = hooked();
        here.exec(DECLARED).unwrap();
        layer.apply(&mut here).expect("layer applies here");
        let here = here.eval("sq(12)").unwrap().display();

        let moved = layer.clone();
        let (there, served) = std::thread::spawn(move || {
            let mut i = Interpreter::new();
            i.register_hook(Rc::new(DeclHook)).unwrap();
            i.exec(DECLARED).unwrap();
            moved.apply(&mut i).expect("layer applies on a worker");
            let served = count_dispatch(&mut i, prepared_jit());
            (i.eval("sq(12)").unwrap().display(), served.get())
        })
        .join()
        .expect("worker thread");

        assert_eq!(here, there);
        assert_eq!(served, 1, "the worker interpreted sq(12) instead of dispatching it");
    }

    #[test]
    fn a_reapplied_layer_hands_back_the_same_jit() {
        let layer = DocumentLayer::new(DECLARED, None);
        let mut interp = hooked();
        interp.exec(DECLARED).unwrap();

        layer.apply(&mut interp).expect("first apply");
        let first = prepared_jit();
        layer.apply(&mut interp).expect("second apply");
        let second = prepared_jit();

        assert!(Rc::ptr_eq(&first, &second), "the second apply rebuilt the jit");

        let served = count_dispatch(&mut interp, second);
        assert_eq!(interp.eval("sq(5)").unwrap().display(), "25");
        assert_eq!(served.get(), 1, "the reapplied layer left the compiled path");
    }

    #[test]
    fn one_thread_serves_two_hook_sets_from_one_source() {
        let layer = DocumentLayer::new(DECLARED, None);

        let mut hooked_interp = hooked();
        hooked_interp.exec(DECLARED).unwrap();
        layer.apply(&mut hooked_interp).expect("hooked host");

        let plain = DocumentLayer::new("fn sq(x) {\n    return x * x\n}\n", None);
        let mut plain_interp = Interpreter::new();
        plain_interp.exec("fn sq(x) {\n    return x * x\n}\n").unwrap();
        plain.apply(&mut plain_interp).expect("plain host");

        layer.apply(&mut hooked_interp).expect("hooked host again");
        assert_eq!(hooked_interp.eval("sq(6)").unwrap().display(), "36");
        assert_eq!(plain_interp.eval("sq(6)").unwrap().display(), "36");
    }
}

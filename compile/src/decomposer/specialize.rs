use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use acord_core::interp::{LambdaDef, Stmt};
use cranelift_module::FuncId;

use super::dynlower::{mentioned_names, Annotations};

pub struct Bound {
    pub at: usize,
    pub param: String,
    pub def: Rc<LambdaDef>,
    pub captures: Vec<String>,
}

impl Bound {
    pub fn capture_param(&self, at: usize) -> String {
        format!("{}${at}", self.param)
    }
}

pub fn captures_of(def: &LambdaDef) -> Vec<String> {
    let mut captures: Vec<String> = mentioned_names(&def.body).into_iter().collect();
    captures.sort();
    captures.retain(|n| !def.params.contains(n));
    captures
}

pub struct Source<'a> {
    pub params: &'a [String],
    pub annotations: &'a Annotations,
    pub body: &'a [Stmt],
}

pub struct Spec {
    pub id: FuncId,
    pub name: String,
    pub of: String,
    pub params: Vec<String>,
    pub annotations: Annotations,
    pub bound: Vec<Bound>,
}

type Key = (String, Vec<(usize, u64)>);

#[derive(Default)]
pub struct Made {
    pub specs: Vec<Rc<Spec>>,
    keys: HashMap<Key, usize>,
    pub uses: HashMap<String, Vec<usize>>,
}

pub struct Specializer<'a> {
    pub sources: HashMap<&'a str, Source<'a>>,
    pub made: RefCell<Made>,
}

impl<'a> Specializer<'a> {
    pub fn new(sources: HashMap<&'a str, Source<'a>>) -> Self {
        Specializer { sources, made: RefCell::new(Made::default()) }
    }

    pub fn find(&self, of: &str, bound: &[(usize, &Rc<LambdaDef>)], caller: &str) -> Option<Rc<Spec>> {
        let key: Key = (of.to_string(), bound.iter().map(|(at, def)| (*at, def.identity)).collect());
        let mut made = self.made.borrow_mut();
        let index = *made.keys.get(&key)?;
        let uses = made.uses.entry(caller.to_string()).or_default();
        if !uses.contains(&index) {
            uses.push(index);
        }
        Some(Rc::clone(&made.specs[index]))
    }

    pub fn parameters(&self, of: &str, bound: &[(usize, &Rc<LambdaDef>)]) -> usize {
        let source = &self.sources[of];
        source.params.len() - bound.len() + bound.iter().map(|(_, def)| captures_of(def).len()).sum::<usize>()
    }

    pub fn add(&self, of: &str, bound: &[(usize, &Rc<LambdaDef>)], id: FuncId, caller: &str) -> Rc<Spec> {
        let source = &self.sources[of];
        let key: Key = (of.to_string(), bound.iter().map(|(at, def)| (*at, def.identity)).collect());
        let mut params: Vec<String> = Vec::new();
        let mut annotations: Vec<Option<String>> = Vec::new();
        for (at, param) in source.params.iter().enumerate() {
            if !bound.iter().any(|(b, _)| *b == at) {
                params.push(param.clone());
                annotations.push(source.annotations.params[at].clone());
            }
        }
        let bound: Vec<Bound> = bound
            .iter()
            .map(|(at, def)| Bound { at: *at, param: source.params[*at].clone(), def: Rc::clone(def), captures: captures_of(def) })
            .collect();
        for b in &bound {
            for at in 0..b.captures.len() {
                params.push(b.capture_param(at));
                annotations.push(None);
            }
        }
        let mut made = self.made.borrow_mut();
        let index = made.specs.len();
        let annotations = Annotations { params: annotations, returns: source.annotations.returns.clone() };
        let spec = Rc::new(Spec { id, name: format!("{of}$spec{index}"), of: of.to_string(), params, annotations, bound });
        made.specs.push(Rc::clone(&spec));
        made.keys.insert(key, index);
        made.uses.entry(caller.to_string()).or_default().push(index);
        spec
    }

    pub fn reached(&self, caller: &str) -> Vec<Rc<Spec>> {
        let made = self.made.borrow();
        let mut seen: Vec<usize> = Vec::new();
        let mut work: Vec<usize> = made.uses.get(caller).cloned().unwrap_or_default();
        while let Some(index) = work.pop() {
            if seen.contains(&index) {
                continue;
            }
            seen.push(index);
            work.extend(made.uses.get(&made.specs[index].name).cloned().unwrap_or_default());
        }
        seen.sort();
        seen.iter().map(|&index| Rc::clone(&made.specs[index])).collect()
    }

    pub fn pending(&self, lowered: usize) -> Option<Rc<Spec>> {
        self.made.borrow().specs.get(lowered).cloned()
    }
}

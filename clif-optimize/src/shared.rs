use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

use cranelift_codegen::ir::{Function, UserExternalName, UserExternalNameRef, UserFuncName};

use super::constants::{Constant, Constants, Symbol};
use super::inline::{Body, Unit};
use super::share::Overlaps;

const FUNCTIONS: u32 = 0;
const DATA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Name {
    Function(String),
    Data(String),
    Constant(u128),
}

pub trait Names {
    fn portable(&self, namespace: u32, index: u32) -> Option<Name>;
    fn local(&self, name: &Name) -> Option<u32>;
}

#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<u128, Arc<Entry>>>,
}

#[derive(Clone, Copy)]
pub struct Shared<'a> {
    pub cache: &'a Cache,
    pub names: &'a dyn Names,
}

pub(crate) struct Entry {
    func: Portable,
    body: Option<PortableBody>,
}

struct Portable {
    func: Function,
    names: Vec<Name>,
}

struct PortableBody {
    func: Portable,
    overlaps: Overlaps,
    limit: usize,
    calls_itself: bool,
}

pub(crate) struct Found {
    pub func: Function,
    pub body: Option<Body>,
}

struct Wide(DefaultHasher, DefaultHasher);

impl Wide {
    fn new() -> Wide {
        let mut second = DefaultHasher::new();
        second.write_u8(1);
        Wide(DefaultHasher::new(), second)
    }

    fn wide(&self) -> u128 {
        (u128::from(self.0.finish()) << 64) | u128::from(self.1.finish())
    }
}

impl Hasher for Wide {
    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
        self.1.write(bytes);
    }

    fn finish(&self) -> u64 {
        self.0.finish()
    }
}

pub fn constant_key(constant: &Constant, names: &dyn Names) -> Option<u128> {
    let mut state = Wide::new();
    constant.bytes.hash(&mut state);
    for pointer in &constant.pointers {
        pointer.offset.hash(&mut state);
        match pointer.target {
            Some((Symbol { namespace, index, colocated }, addend)) => {
                names.portable(namespace, index)?.hash(&mut state);
                (colocated, addend).hash(&mut state);
            }
            None => 0u8.hash(&mut state),
        }
    }
    Some(state.wide())
}

fn portable_names(func: &Function, names: &dyn Names) -> Option<Vec<Name>> {
    func.params.user_named_funcs().values().map(|name| names.portable(name.namespace, name.index)).collect()
}

fn canonical_text(func: &Function) -> String {
    let mut func = func.clone();
    let refs: Vec<(UserExternalNameRef, u32)> = func.params.user_named_funcs().iter().map(|(at, name)| (at, name.namespace)).collect();
    for (at, namespace) in refs {
        func.params.reset_user_func_name(at, UserExternalName { namespace, index: at.as_u32() });
    }
    func.name = UserFuncName::default();
    func.display().to_string()
}

impl Shared<'_> {
    pub(crate) fn key(&self, unit: &Unit, keys: &HashMap<u32, Option<u128>>, bodies: &HashMap<u32, Body>, constants: &Constants) -> Option<u128> {
        let mut state = Wide::new();
        self.names.portable(FUNCTIONS, unit.id)?.hash(&mut state);
        canonical_text(&unit.func).hash(&mut state);
        portable_names(&unit.func, self.names)?.hash(&mut state);
        unit.limit.hash(&mut state);
        format!("{:?}", unit.no_alias).hash(&mut state);
        unit.overlaps.fingerprint(&mut state);
        let table = unit.func.params.user_named_funcs();
        let mut functions: Vec<u32> = table.values().filter(|name| name.namespace == FUNCTIONS).map(|name| name.index).collect();
        let mut data: Vec<u32> = table.values().filter(|name| name.namespace == DATA).map(|name| name.index).collect();
        let mut seen: std::collections::HashSet<u32> = data.iter().copied().collect();
        let mut next = 0;
        while let Some(&index) = data.get(next) {
            next += 1;
            self.names.portable(DATA, index)?.hash(&mut state);
            let Some(constant) = constants.get(&index) else {
                0u8.hash(&mut state);
                continue;
            };
            1u8.hash(&mut state);
            constant.bytes.hash(&mut state);
            for pointer in &constant.pointers {
                pointer.offset.hash(&mut state);
                let Some((Symbol { namespace, index, colocated }, addend)) = pointer.target else {
                    0u8.hash(&mut state);
                    continue;
                };
                self.names.portable(namespace, index)?.hash(&mut state);
                (colocated, addend).hash(&mut state);
                match namespace {
                    DATA if seen.insert(index) => data.push(index),
                    FUNCTIONS => functions.push(index),
                    _ => {}
                }
            }
        }
        for id in functions {
            match bodies.contains_key(&id) {
                true => (*keys.get(&id)?)?.hash(&mut state),
                false => 0u128.hash(&mut state),
            }
        }
        Some(state.wide())
    }

    pub(crate) fn found(&self, key: u128, own: u32) -> Option<Found> {
        let entry = self.cache.entries.lock().expect("the shared cache is never poisoned").get(&key).cloned()?;
        let body = entry.body.as_ref().map(|body| Body {
            func: self.localized(&body.func, own),
            overlaps: body.overlaps.clone(),
            limit: body.limit,
            calls_itself: body.calls_itself,
        });
        Some(Found { func: self.localized(&entry.func, own), body })
    }

    pub(crate) fn keep(&self, key: u128, func: &Function, body: Option<&Body>) {
        let Some(func) = self.portable(func) else { return };
        let body = match body {
            Some(body) => match self.portable(&body.func) {
                Some(portable) => Some(PortableBody { func: portable, overlaps: body.overlaps.clone(), limit: body.limit, calls_itself: body.calls_itself }),
                None => return,
            },
            None => None,
        };
        self.cache.entries.lock().expect("the shared cache is never poisoned").entry(key).or_insert_with(|| Arc::new(Entry { func, body }));
    }

    fn portable(&self, func: &Function) -> Option<Portable> {
        Some(Portable { func: func.clone(), names: portable_names(func, self.names)? })
    }

    fn localized(&self, portable: &Portable, own: u32) -> Function {
        let mut func = portable.func.clone();
        let refs: Vec<(UserExternalNameRef, u32)> = func.params.user_named_funcs().iter().map(|(at, name)| (at, name.namespace)).collect();
        for ((at, namespace), name) in refs.into_iter().zip(&portable.names) {
            let index = self.names.local(name).unwrap_or_else(|| panic!("{name:?} is declared in every module whose function has this key"));
            func.params.reset_user_func_name(at, UserExternalName { namespace, index });
        }
        func.name = UserFuncName::user(FUNCTIONS, own);
        func
    }
}

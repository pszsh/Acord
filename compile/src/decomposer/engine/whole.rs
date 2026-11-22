use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use acord_core::interp::{integer_of, value_is_kind, whole_number, Expr, Interpreter, Op, Stmt, Value};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Linkage, Module};

use super::{declare_entry, define_dynamic, is_buffer, is_whole, Candidate, Decomposer};
use crate::decomposer::accumulate;
use crate::decomposer::batch::Batch;
use crate::decomposer::callrt::{self, carry, take_carried, take_failure, CallState, Carried, CarriedArray, CARRIED, PENDING};
use crate::decomposer::cut::{self, entry_site, mark_exact, Learn, Owner, Site, Target, Unsigned};
use crate::decomposer::dynlower::{Annotations, DynPlan};
use crate::decomposer::arrt::{fits_width, from_wholes, into_width, release, wholes, width_of, Stored};
use crate::decomposer::dynrt::{boxed, unboxed};
use crate::decomposer::lower::{
    buffered_signature, define_entry, lent_params, lower_function, signature_at, signature_with, FnPlan, Lent, LowerCtx, Width,
};
use crate::decomposer::interval::Interval;
use crate::decomposer::ranges::Ranges;
use crate::decomposer::resolve::{globals_read, holds_values, variant_name, Kind, Resolved};
use crate::decomposer::strrt::RtSym;

const TRIAL_NS: u128 = 100_000;
const TRIAL_RUNS: u32 = 16;
const LONG_CALL_NS: u128 = 10_000;

#[derive(Default)]
pub(super) struct Whole {
    pub entries: HashMap<String, WholeEntry>,
    pub owners: HashMap<String, Rc<Owner>>,
    pub fn_ids: HashMap<String, FuncId>,
    pub fn_params: HashMap<String, Vec<Kind>>,
    pub fn_ret: HashMap<String, Kind>,
}

pub(super) struct WholeEntry {
    pub entry: *const u8,
    pub params: Vec<Kind>,
    pub ret: Kind,
}

pub struct WholeTarget {
    key: String,
    entry: *const u8,
    params: Vec<Kind>,
    ret: Kind,
    owner: Rc<Owner>,
}

pub(super) struct Trial {
    whole_ns: u128,
    float_ns: u128,
    whole_best: u128,
    float_best: u128,
    runs: u32,
    whole: Option<bool>,
}

impl Default for Trial {
    fn default() -> Self {
        Trial { whole_ns: 0, float_ns: 0, whole_best: u128::MAX, float_best: u128::MAX, runs: 0, whole: None }
    }
}

impl Trial {
    fn record(&mut self, whole_ns: u128, float_ns: u128, agree: bool) {
        self.whole_ns += whole_ns;
        self.float_ns += float_ns;
        self.whole_best = self.whole_best.min(whole_ns);
        self.float_best = self.float_best.min(float_ns);
        self.runs += 1;
        if !agree {
            self.whole = Some(true);
            return;
        }
        let long = self.whole_best.min(self.float_best) >= LONG_CALL_NS;
        let (whole, float) = match long {
            true => (self.whole_best, self.float_best),
            false => (self.whole_ns, self.float_ns),
        };
        let enough = match long {
            true => self.runs >= 3,
            false => self.runs >= 2 && whole.min(float) >= TRIAL_NS,
        };
        let clear = whole * 10 < float * 9 || float * 10 < whole * 9;
        if enough && clear || self.runs >= TRIAL_RUNS {
            self.whole = Some(whole <= float);
        }
    }
}

pub(super) struct Planned {
    pub whole: Whole,
    pub entries: Vec<(String, FuncId)>,
}

pub enum WholeArgs {
    Narrow(Vec<u64>, Vec<i64>),
    Wide(Vec<u128>, Vec<i64>),
}

impl WholeArgs {
    fn discard(self) {
        let (WholeArgs::Narrow(_, arrays) | WholeArgs::Wide(_, arrays)) = self;
        for handle in arrays {
            release(handle);
        }
    }
}

enum Word {
    Whole(i128),
    Bits(u64),
    Array(i64),
}

pub(super) struct FloatRun {
    pub ran: Result<Value, String>,
    pub past_exact: bool,
}

fn calls_crate(body: &[Stmt]) -> bool {
    let mut found = false;
    for s in body {
        s.visit_exprs(&mut |e| {
            found |= matches!(e, Expr::Path { segments, .. } if segments.first().map(String::as_str) == Some("crate"));
        });
    }
    found
}

fn reaching_crates(candidates: &[Candidate]) -> HashSet<String> {
    let mut reach: HashSet<String> = candidates.iter().filter(|c| calls_crate(&c.body)).map(|c| c.name.clone()).collect();
    loop {
        let more: Vec<String> = candidates
            .iter()
            .filter(|c| !reach.contains(&c.name) && c.callees.iter().any(|callee| reach.contains(callee)))
            .map(|c| c.name.clone())
            .collect();
        if more.is_empty() {
            return reach;
        }
        reach.extend(more);
    }
}

fn as_whole(kind: Kind, whole: bool, stored: impl FnOnce() -> Stored) -> Kind {
    match (kind, whole) {
        (Kind::Num, true) => Kind::Int,
        (Kind::NumArray, true) => Kind::IntArray(stored()),
        (other, _) => other,
    }
}

fn read<T: Copy>(base: *const u8, slot: usize) -> T {
    unsafe { (base.add(slot * 16) as *const T).read_unaligned() }
}

fn write<T>(base: *mut u8, v: T) {
    unsafe { (base as *mut T).write_unaligned(v) }
}

pub(super) struct WholeInputs {
    pub candidates: Vec<Candidate>,
    pub clean: HashSet<String>,
    pub kinds: HashMap<String, HashMap<String, Kind>>,
    pub fn_ret: HashMap<String, Kind>,
    pub fn_ids: HashMap<String, FuncId>,
}

pub(super) struct Built<'a> {
    pub module: &'a mut JITModule,
    pub disasm: Option<&'a std::cell::RefCell<Vec<(String, String)>>>,
    pub candidates: &'a [Candidate],
    pub clean: &'a HashSet<String>,
    pub kinds: &'a HashMap<String, HashMap<String, Kind>>,
    pub fn_ret: &'a HashMap<String, Kind>,
    pub fn_ids: &'a HashMap<String, FuncId>,
    pub batch: &'a mut Batch,
    pub generation: u32,
}

impl Decomposer {
    pub(super) fn plan_whole(&self, built: Built) -> Result<Planned, String> {
        let Built { module, disasm, candidates, clean, kinds, fn_ret, fn_ids, batch, generation } = built;
        let symbol = |name: &str| match generation {
            0 => format!("{name}$int"),
            n => format!("{name}$int@{n}"),
        };
        let crates = reaching_crates(candidates);
        let mut planned: Vec<Rc<Owner>> = Vec::new();
        for c in candidates {
            if !clean.contains(&c.name) || crates.contains(&c.name) {
                continue;
            }
            let (Some(resolved), Some(&ret)) = (kinds.get(&c.name), fn_ret.get(&c.name)) else { continue };
            let var_kinds = self.whole_kinds(&c.of, &c.params, resolved);
            let ret = self.whole_result(&c.of, ret);
            if !self.takes_integers(&c.name, &c.params, &c.body, &var_kinds, ret, fn_ret) {
                continue;
            }
            let body = mark_exact(&c.body, &self.integral.exact_divisions(&c.of));
            let owner = Owner {
                name: c.name.clone(),
                of: c.of.clone(),
                params: c.params.clone(),
                body: Rc::new(body),
                kinds: var_kinds,
                ret,
                unsigned: Unsigned::default(),
            };
            planned.push(Rc::new(owner));
        }

        let mut whole_ids: HashMap<String, FuncId> = HashMap::new();
        for owner in &planned {
            let kinds = param_kinds(owner);
            let lends = lent_params(&owner.params, &kinds, &owner.body, &self.lending);
            let sig = signature_with(module, &kinds, &lends, owner.ret, self.limits.call_depth.is_some(), &self.layouts.borrow(), &self.ranges.parameters(&owner.name));
            let id = module
                .declare_function(&symbol(&owner.name), Linkage::Export, &sig)
                .map_err(|e| e.to_string())?;
            whole_ids.insert(owner.name.clone(), id);
        }
        let all: HashMap<String, Rc<Owner>> = planned.iter().map(|o| (o.name.clone(), o.clone())).collect();
        let mut maps = self.whole_maps(clean, candidates, fn_ret, fn_ids, &whole_ids, &all);

        let mut lowered: HashSet<String> = HashSet::new();
        {
            let ctx = LowerCtx { disasm, spill_room: None, ..self.ctx_with(&maps) };
            for owner in &planned {
                let accumulating = accumulating(owner);
                let (lowering, accumulates) = match &accumulating {
                    Some((op, lowering)) => (lowering, Some(*op)),
                    None => (owner, None),
                };
                let plan = FnPlan {
                    given: None,
                    name: &owner.name,
                    of: &owner.of,
                    var_kinds: &lowering.kinds,
                    ret_kind: owner.ret,
                    params: &owner.params,
                    body: &lowering.body,
                    width: Width::Narrow,
                    buffered: false,
                    counts_depth: true,
                    owner: Some(lowering),
                    accumulates,
                    resumed: &[],
                };
                if lower_function(module, &ctx, &plan, whole_ids[&owner.name], batch).is_ok() {
                    lowered.insert(owner.name.clone());
                }
            }
        }
        let ok = settled(candidates, &all, lowered);

        let mut entries = Vec::new();
        for owner in planned.iter().filter(|o| ok.contains(&o.name)) {
            let params = param_kinds(owner);
            let entry = declare_entry(module, &symbol(&owner.name))?;
            let depth = self.limits.call_depth.is_some();
            let lent = Lent { params: &self.lent[&owner.name], release: self.rt["acord_arr_release"] };
            define_entry(module, whole_ids[&owner.name], entry, &params, owner.ret, depth, Some(lent), &self.layouts.borrow(), &self.ranges.parameters(&owner.name),batch)?;
            entries.push((owner.name.clone(), entry));
        }
        let kept: HashMap<String, FuncId> = whole_ids.into_iter().filter(|(n, _)| ok.contains(n)).collect();
        let owners: HashMap<String, Rc<Owner>> = all.into_iter().filter(|(n, _)| ok.contains(n)).collect();
        let rebuilt = self.whole_maps(clean, candidates, fn_ret, fn_ids, &kept, &owners);
        maps.fn_ids = rebuilt.fn_ids;
        maps.fn_params = rebuilt.fn_params;
        maps.fn_ret = rebuilt.fn_ret;
        maps.owners = owners;
        Ok(Planned { whole: maps, entries })
    }

    fn whole_maps(
        &self,
        clean: &HashSet<String>,
        candidates: &[Candidate],
        fn_ret: &HashMap<String, Kind>,
        fn_ids: &HashMap<String, FuncId>,
        whole_ids: &HashMap<String, FuncId>,
        owners: &HashMap<String, Rc<Owner>>,
    ) -> Whole {
        let mut maps = Whole { fn_ret: fn_ret.clone(), owners: owners.clone(), ..Whole::default() };
        for c in candidates.iter().filter(|c| clean.contains(&c.name)) {
            let Some(&float_id) = fn_ids.get(&c.name) else { continue };
            match (whole_ids.get(&c.name), owners.get(&c.name)) {
                (Some(&id), Some(owner)) => {
                    maps.fn_ids.insert(c.name.clone(), id);
                    maps.fn_params.insert(c.name.clone(), param_kinds(owner));
                    maps.fn_ret.insert(c.name.clone(), owner.ret);
                }
                _ => {
                    maps.fn_ids.insert(c.name.clone(), float_id);
                    maps.fn_params.insert(c.name.clone(), c.kinds.clone());
                }
            }
        }
        maps
    }

    fn takes_integers(&self, variant: &str, params: &[String], body: &[Stmt], var_kinds: &HashMap<String, Kind>, ret: Kind, fn_ret: &HashMap<String, Kind>) -> bool {
        let whole = |k: &Kind| matches!(k, Kind::Int | Kind::IntArray(_));
        (whole(&ret) || var_kinds.values().any(whole))
            && !self.learned.borrow().assumed.contains_key(variant)
            && ret != Kind::Value
            && globals_read(params, body, var_kinds, &self.globals).is_empty()
            && !holds_values(body, var_kinds, fn_ret, &self.layouts)
    }

    pub(super) fn plan_variant_whole(
        &self,
        module: &mut JITModule,
        name: &str,
        kinds: &[Kind],
        resolved: &Resolved,
        batch: &mut Batch,
    ) -> Option<(FuncId, Rc<Owner>)> {
        let cand = self.candidates.get(name)?;
        if self.reaches_crate(name) {
            return None;
        }
        let var_kinds = self.whole_kinds(name, &cand.params, &resolved.var_kinds);
        let ret = self.whole_result(name, resolved.ret_kind);
        if !self.takes_integers(&variant_name(name, kinds), &cand.params, &cand.body, &var_kinds, ret, &self.whole.borrow().fn_ret) {
            return None;
        }
        let body = mark_exact(&cand.body, &self.integral.exact_divisions(name));
        let owner = Rc::new(Owner {
            name: variant_name(name, kinds),
            of: name.to_string(),
            params: cand.params.clone(),
            body: Rc::new(body),
            kinds: var_kinds,
            ret,
            unsigned: Unsigned::default(),
        });
        let depth = self.limits.call_depth.is_some();
        let symbol = {
            let mut c = self.name_counter.borrow_mut();
            *c += 1;
            format!("{name}$int{}", *c)
        };
        let params = param_kinds(&owner);
        let lends = lent_params(&owner.params, &params, &owner.body, &self.lending);
        let sig = signature_with(module, &params, &lends, owner.ret, depth, &self.layouts.borrow(), &self.ranges.parameters(&owner.name));
        let id = module.declare_function(&symbol, Linkage::Export, &sig).ok()?;
        let plan = FnPlan {
            given: None,
            name: &owner.name,
            of: &owner.of,
            var_kinds: &owner.kinds,
            ret_kind: owner.ret,
            params: &owner.params,
            body: &owner.body,
            width: Width::Narrow,
            buffered: false,
            counts_depth: true,
            owner: Some(&owner),
            accumulates: None,
            resumed: &[],
        };
        lower_function(module, &self.ctx_with(&self.whole.borrow()), &plan, id, batch).ok()?;
        let entry = declare_entry(module, &symbol).ok()?;
        let lent = Lent { params: &lends, release: self.rt["acord_arr_release"] };
        define_entry(module, id, entry, &params, owner.ret, depth, Some(lent), &self.layouts.borrow(), &self.ranges.parameters(&owner.name), batch).ok()?;
        Some((entry, owner))
    }

    fn whole_kinds(&self, of: &str, params: &[String], resolved: &HashMap<String, Kind>) -> HashMap<String, Kind> {
        let whole_params = self.integral.whole_params(of);
        resolved
            .iter()
            .map(|(name, &kind)| {
                let whole = match params.iter().position(|p| p == name) {
                    Some(at) => whole_params.get(at).copied().unwrap_or(false),
                    None => self.integral.local_is_whole(of, name),
                };
                (name.clone(), as_whole(kind, whole, || self.ranges.stored(of, name)))
            })
            .collect()
    }

    fn whole_result(&self, of: &str, kind: Kind) -> Kind {
        as_whole(kind, self.integral.returns_whole(of), || self.ranges.returned(of))
    }

    fn reaches_crate(&self, name: &str) -> bool {
        let names: HashSet<String> = self.candidates.keys().cloned().collect();
        let mut seen: HashSet<String> = HashSet::new();
        let mut todo = vec![name.to_string()];
        while let Some(next) = todo.pop() {
            if !seen.insert(next.clone()) {
                continue;
            }
            let Some(cand) = self.candidates.get(&next) else { continue };
            if calls_crate(&cand.body) {
                return true;
            }
            let mut callees = HashSet::new();
            for stmt in &cand.body {
                super::collect_calls_stmt(stmt, &names, &mut callees);
            }
            todo.extend(callees);
        }
        false
    }

    fn ctx_with<'a>(&'a self, maps: &'a Whole) -> LowerCtx<'a> {
        LowerCtx {
            libm: &self.libm,
            rt: &self.rt,
            fn_ids: &maps.fn_ids,
            crate_ids: &self.crate_ids,
            crate_flat_ids: &self.crate_flat_ids,
            fn_ret: &maps.fn_ret,
            typed: &self.typed,
            lent: &self.lent,
            lending: &self.lending,
            layouts: &self.layouts,
            integral: &self.integral,
            ranges: &self.ranges,
            disasm: None,
            limits: self.limits,
            fn_params: Some(&maps.fn_params),
            owners: Some(&maps.owners),
            sites: Some(&self.sites),
            spill_room: Some(self.spill.borrow().len()),
            notes: self.noted_floats,
            wide_ids: None,
            pool: &self.pool,
            globals: &self.globals,
        }
    }

    pub(super) fn call_typed(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
        self.enter();
        let ran = self.call_typed_entered(interp, depth, name, args);
        if callrt::leave() {
            self.learn();
        }
        ran
    }

    fn call_typed_entered(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value]) -> Option<Result<Value, String>> {
        let candidate = self.candidates.get(name)?;
        if !candidate.typed {
            return None;
        }
        let kinds: Vec<Kind> = args.iter().map(|v| self.value_kind(v)).collect::<Option<_>>()?;
        if self.variant(name, &kinds).is_some() && !self.relies_hold(interp, name, &kinds) {
            return None;
        }
        if candidate.whole_params.iter().zip(args).any(|(whole, v)| *whole && !value_is_kind(v, "int")) {
            return None;
        }
        if candidate.states_int && self.integral.whole_params(name).iter().zip(args).any(|(whole, v)| *whole && !is_whole(v)) {
            return None;
        }
        let whole_allowed = interp.enabled("i64") && !candidate.states_float;
        let target = match whole_allowed && self.within_proved_parameters(name, args) {
            true => self.whole_target(name, args),
            false => None,
        };
        let Some((target, whole)) = target.and_then(|t| self.whole_args(&t, args).map(|w| (t, w))) else {
            if !self.floats_answer_for(interp) {
                return None;
            }
            return self.call_float(interp, depth, name, args).filter(|float| !float.past_exact).map(|float| float.ran);
        };
        let chosen = match self.noted_floats {
            true => self.trials.borrow().get(&target.key).and_then(|t| t.whole),
            false => Some(true),
        };
        match chosen {
            Some(true) => Some(self.run_whole(interp, depth, &target, whole)),
            Some(false) => match self.call_float(interp, depth, name, args) {
                Some(float) if !float.past_exact => {
                    whole.discard();
                    Some(float.ran)
                }
                Some(_) => {
                    self.keep_whole(&target.key);
                    Some(self.run_whole(interp, depth, &target, whole))
                }
                None => Some(self.run_whole(interp, depth, &target, whole)),
            },
            None => Some(self.trial(interp, depth, name, args, &target, whole)),
        }
    }

    fn rebuild_whole(&self) {
        let Some(inputs) = &self.whole_inputs else { return };
        let generation = {
            let mut c = self.name_counter.borrow_mut();
            *c += 1;
            *c
        };
        let mut module = self.module.borrow_mut();
        let mut batch = Batch::default();
        let built = Built {
            module: &mut module,
            disasm: None,
            candidates: &inputs.candidates,
            clean: &inputs.clean,
            kinds: &inputs.kinds,
            fn_ret: &inputs.fn_ret,
            fn_ids: &inputs.fn_ids,
            batch: &mut batch,
            generation,
        };
        let planned = self.plan_whole(built).expect("the integer build planned once plans again");
        batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).expect("a rebuilt integer function defines");
        module.finalize_definitions().expect("a rebuilt integer module finalizes");
        *self.whole.borrow_mut() = finish(planned, &module);
    }

    fn floats_answer_for(&self, interp: &Interpreter) -> bool {
        self.noted_floats || !interp.enabled("i64")
    }

    fn whole_target(&self, name: &str, args: &[Value]) -> Option<WholeTarget> {
        let kinds: Vec<Kind> = args.iter().map(|v| self.value_kind(v)).collect::<Option<_>>()?;
        let key = variant_name(name, &kinds);
        {
            let whole = self.whole.borrow();
            if let (Some(entry), Some(owner)) = (whole.entries.get(&key), whole.owners.get(&key)) {
                let (entry, params, ret, owner) = (entry.entry, entry.params.clone(), entry.ret, owner.clone());
                return Some(WholeTarget { key, entry, params, ret, owner });
            }
        }
        self.variant(name, &kinds)?;
        let made = self.made_whole.borrow();
        let (entry, owner) = made.get(&key)?;
        let (entry, params, ret, owner) = (entry.entry, entry.params.clone(), entry.ret, owner.clone());
        Some(WholeTarget { key, entry, params, ret, owner })
    }

    fn within_proved_parameters(&self, name: &str, args: &[Value]) -> bool {
        let numbers = self.ranges.parameters(name).iter().zip(args).all(|(given, v)| {
            given.is_unknown() || matches!(v, Value::Number(_)) && integer_of(v).is_some_and(|k| given.holds(k))
        });
        numbers && args.iter().enumerate().all(|(at, v)| self.elements_held(name, at, v) && self.lengths_held(self.ranges.parameter_class(name, at), v))
    }

    fn lengths_held(&self, class: Option<usize>, v: &Value) -> bool {
        let (Some(class), Value::Array(items)) = (class, v) else { return true };
        let length = self.ranges.class_length(class);
        let element = self.ranges.element_class(class);
        length.is_none_or(|k| items.len() as i64 == k) && items.iter().all(|item| self.lengths_held(element, item))
    }

    fn elements_held(&self, name: &str, at: usize, v: &Value) -> bool {
        let Value::Array(items) = v else { return true };
        let held = self.ranges.parameter_held(name, at);
        held.is_unknown() || items.iter().all(|item| matches!(item, Value::Number(_)) && integer_of(item).is_some_and(|k| held.holds(k)))
    }

    fn keep_whole(&self, key: &str) {
        self.trials.borrow_mut().entry(key.to_string()).or_default().whole = Some(true);
    }

    fn trial(&self, interp: &mut Interpreter, depth: u32, name: &str, args: &[Value], target: &WholeTarget, whole: WholeArgs) -> Result<Value, String> {
        let whole_first = self.trials.borrow().get(&target.key).is_none_or(|t| t.runs % 2 == 0);
        let (exact, whole_ns, float, float_ns);
        if whole_first {
            let started = Instant::now();
            exact = self.run_whole(interp, depth, target, whole);
            whole_ns = started.elapsed().as_nanos();
            let started = Instant::now();
            float = self.call_float(interp, depth, name, args);
            float_ns = started.elapsed().as_nanos();
        } else {
            let started = Instant::now();
            float = self.call_float(interp, depth, name, args);
            float_ns = started.elapsed().as_nanos();
            let started = Instant::now();
            exact = self.run_whole(interp, depth, target, whole);
            whole_ns = started.elapsed().as_nanos();
        }
        if let Some(float) = float {
            let agree = !float.past_exact
                && match (&exact, &float.ran) {
                    (Ok(a), Ok(b)) => a.display() == b.display(),
                    (Err(a), Err(b)) => a == b,
                    _ => false,
                };
            self.trials.borrow_mut().entry(target.key.clone()).or_default().record(whole_ns, float_ns, agree);
        }
        exact
    }

    fn whole_args(&self, target: &WholeTarget, args: &[Value]) -> Option<WholeArgs> {
        if args.len() != target.params.len() {
            return None;
        }
        let mut words: Vec<Word> = Vec::with_capacity(args.len());
        for (v, &kind) in args.iter().zip(&target.params) {
            match self.whole_word(v, kind) {
                Some(word) => words.push(word),
                None => {
                    for word in words {
                        if let Word::Array(handle) = word {
                            release(handle);
                        }
                    }
                    return None;
                }
            }
        }
        let arrays: Vec<i64> = words.iter().filter_map(|w| if let Word::Array(h) = w { Some(*h) } else { None }).collect();
        let narrow = words.iter().all(|w| !matches!(w, Word::Whole(i) if i64::try_from(*i).is_err()));
        Some(match narrow {
            true => WholeArgs::Narrow(
                words
                    .iter()
                    .map(|w| match *w {
                        Word::Whole(i) => i as i64 as u64,
                        Word::Bits(b) => b,
                        Word::Array(h) => h as u64,
                    })
                    .collect(),
                arrays,
            ),
            false => WholeArgs::Wide(
                words
                    .iter()
                    .map(|w| match *w {
                        Word::Whole(i) => i as u128,
                        Word::Bits(b) => b as u128,
                        Word::Array(h) => h as u64 as u128,
                    })
                    .collect(),
                arrays,
            ),
        })
    }

    fn whole_word(&self, v: &Value, kind: Kind) -> Option<Word> {
        let whole = |v: &Value| match v {
            Value::Number(n) if *n == 0.0 && n.is_sign_negative() => None,
            Value::Number(_) => integer_of(v),
            _ => None,
        };
        match (kind, v) {
            (Kind::Int, _) => whole(v).map(Word::Whole),
            (Kind::IntArray(stored), Value::Array(items)) => {
                let values = items.iter().map(|item| whole(item).filter(|&i| stored.holds_value(i))).collect::<Option<Vec<i128>>>()?;
                Some(Word::Array(from_wholes(&values, stored)))
            }
            (Kind::Num, Value::Number(n)) => Some(Word::Bits(n.to_bits())),
            (Kind::Bool, Value::Bool(b)) => Some(Word::Bits(if *b { 1.0f64 } else { 0.0 }.to_bits())),
            _ if is_buffer(kind) && self.value_kind(v) == Some(kind) => self.marshal_value(v).map(|bits| Word::Array(bits as i64)),
            _ => None,
        }
    }

    fn run_whole(&self, interp: &mut Interpreter, depth: u32, target: &WholeTarget, args: WholeArgs) -> Result<Value, String> {
        self.enter();
        let mut state = CallState::new(interp as *mut Interpreter, self as *const Decomposer, depth, self.spill_ptr());
        let (raw, width) = match args {
            WholeArgs::Narrow(words, _) => {
                let run = unsafe {
                    std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *const u64) -> i64>(target.entry)
                };
                let bits = run(&mut state, words.as_ptr()) as u64 as u128;
                match state.status {
                    PENDING => {
                        let mut out = [0u128; 1];
                        settle(&mut state, out.as_mut_ptr() as *mut u8);
                        (out[0], Width::Narrow)
                    }
                    _ => (bits, Width::Narrow),
                }
            }
            WholeArgs::Wide(mut slots, _) => {
                let site = entry_site(&self.sites, &target.owner, target.ret);
                let mut out = [0u128; 1];
                self.resume(&mut state, site, slots.as_mut_ptr() as *mut u8, out.as_mut_ptr() as *mut u8);
                (out[0], Width::Wide)
            }
        };
        let ran = match state.status {
            0 => Ok(self.whole_value(target.ret, raw, width)),
            CARRIED => Ok(self.carried_value(take_carried(&mut state))),
            _ => Err(take_failure()),
        };
        callrt::leave();
        ran
    }

    #[cfg(test)]
    pub(super) fn whole_runs(&self, name: &str) -> u32 {
        self.trials.borrow().get(name).map_or(0, |t| t.runs)
    }

    #[cfg(test)]
    pub(super) fn entered_through_rust(&self) -> usize {
        let sites = self.sites.borrow();
        self.conts.borrow().keys().filter(|&&(id, target)| target == Target::Wide && sites[id].enters).count()
    }

    #[cfg(test)]
    pub(super) fn continued_on_dynamic_values(&self) -> usize {
        self.conts.borrow().keys().filter(|&&(_, target)| target == Target::Big).count()
    }

    #[cfg(test)]
    pub(super) fn continued(&self, target: Target) -> usize {
        self.conts.borrow().iter().filter(|&(&(_, at), built)| at == target && built.is_some()).count()
    }

    #[cfg(test)]
    pub(super) fn keep_float(&self, name: &str) {
        self.trials.borrow_mut().entry(name.to_string()).or_default().whole = Some(false);
    }

    #[cfg(test)]
    pub(super) fn kept_whole(&self, name: &str) -> Option<bool> {
        self.trials.borrow().get(name).and_then(|t| t.whole)
    }

    fn whole_value(&self, ret: Kind, raw: u128, width: Width) -> Value {
        match (ret, width) {
            (Kind::Int, Width::Wide) => whole_number(raw as i128),
            (Kind::Int, _) => whole_number(raw as u64 as i64 as i128),
            (other, _) => self.rebuild_result(other, raw as u64 as i64),
        }
    }

    pub(super) fn spill_ptr(&self) -> *mut u8 {
        self.spill.borrow_mut().as_mut_ptr() as *mut u8
    }

    pub(super) fn resume(&self, ctx: *mut CallState, id: usize, locals: *mut u8, out: *mut u8) {
        let site = self.sites.borrow()[id].clone();
        if site.call.is_none() {
            callrt::drop_carried();
        }
        let mut grew = false;
        if let Some(Learn::TwoSlots(class)) = site.learns
            && self.ranges.learn_two_slots(class)
        {
            self.conts.borrow_mut().retain(|&(_, target), _| target == Target::Big);
            self.wide.borrow_mut().take();
            self.narrow.borrow_mut().take();
            grew = true;
        }
        let widened = match site.learns {
            Some(Learn::Field(class, residue)) => self.ranges.unbind_field(class, residue),
            Some(Learn::Unguarded(guard)) => self.ranges.unguard(guard),
            _ => false,
        };
        if widened && matches!(site.learns, Some(Learn::Unguarded(_))) {
            self.rebuild_whole();
        }
        if site.width == Width::Narrow && (widened | self.fields_seen(&site, locals)) {
            self.conts.borrow_mut().retain(|&(_, target), _| target != Target::Narrow);
            self.narrow.borrow_mut().take();
            grew = true;
        }
        if site.width == Width::Narrow && site.call.is_none() && site.learns.is_none() && self.learn_unsigned(&site) {
            self.conts.borrow_mut().retain(|&(_, target), _| target != Target::Narrow);
            self.narrow.borrow_mut().take();
            grew = true;
        }
        let carried = site.call.as_ref().map(|_| take_carried(ctx));
        let carried = match site.width {
            Width::Narrow => self.unraw_locals(&site, locals, carried, &|class| self.ranges.needs_two_slots(class)),
            _ => carried,
        };
        let target = match carried {
            Some(Carried::Value(_)) => Target::Big,
            _ => site.target,
        };
        let unsigned = self.unsigned_of(&site.owner.of);
        let one_slot = site.width == Width::Narrow && matches!(carried, None | Some(Carried::Array(_)));
        if target == Target::Wide
            && one_slot
            && (grew || self.knew_less(&site, &unsigned))
            && let Some(built) = self.continuation(id, &site, Target::Narrow)
            && held_as(&built, &site, locals, carried.as_ref())
            && never_below_zero(&unsigned, &site, locals)
        {
            return self.run_resumed(ctx, &site, &built, locals, carried, out);
        }
        let carried = match site.width {
            Width::Narrow => self.unraw_locals(&site, locals, carried, &|_| true),
            _ => carried,
        };
        if target == Target::Wide
            && let Some(built) = self.continuation(id, &site, Target::Wide)
            && held_as(&built, &site, locals, carried.as_ref())
        {
            return self.run_resumed(ctx, &site, &built, locals, carried, out);
        }
        match self.continuation(id, &site, Target::Big) {
            Some(built) => self.run_big(ctx, &site, built.entry, locals, carried, out),
            None => callrt::fail_with(ctx, format!("the rest of '{}' could not be compiled", site.owner.name)),
        }
    }

    fn learn_unsigned(&self, site: &Site) -> bool {
        let of = &site.owner.of;
        let mut all = self.unsigned.borrow_mut();
        match cut::statement_at(&site.owner.body, &site.path) {
            Stmt::Let(name, _, _) | Stmt::Assign(name, _) if site.owner.kinds.get(name) == Some(&Kind::Int) => {
                all.entry(of.clone()).or_default().names.insert(name.clone())
            }
            Stmt::PathAssign(Expr::Index(base, at), _) => match base_field(&self.ranges, of, base, at) {
                Some(field) => all.entry(of.clone()).or_default().fields.insert(field),
                None => false,
            },
            _ => false,
        }
    }

    fn raw_residues(&self, class: usize) -> Vec<i64> {
        let all = self.unsigned.borrow();
        let mut found: Vec<i64> = all.values().flat_map(|u| u.fields.iter()).filter(|&&(held, _)| self.ranges.same_class(held, class)).map(|&(_, residue)| residue).collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    fn unrawed(&self, handle: i64, class: usize) -> Option<i64> {
        if width_of(handle) != Stored::I64 || !self.ranges.class_trusted(class) {
            return None;
        }
        let stride = self.ranges.stride(class);
        let residues = self.raw_residues(class);
        if stride < 2 || residues.is_empty() {
            return None;
        }
        let values: Vec<i128> = wholes(handle)
            .into_iter()
            .enumerate()
            .map(|(at, v)| match residues.contains(&((at as i64).rem_euclid(stride))) && v < 0 {
                true => v + (1i128 << 64),
                false => v,
            })
            .collect();
        Some(from_wholes(&values, Stored::I128))
    }

    fn unraw_locals(&self, site: &Site, locals: *mut u8, carried: Option<Carried>, leaving: &dyn Fn(usize) -> bool) -> Option<Carried> {
        for (at, (name, kind)) in site.locals.iter().enumerate() {
            if !matches!(kind, Kind::IntArray(_)) {
                continue;
            }
            let Some(class) = self.ranges.class(&site.owner.of, name).filter(|&class| leaving(class)) else { continue };
            let handle = read::<i64>(locals, at);
            if let Some(converted) = self.unrawed(handle, class) {
                write(unsafe { locals.add(at * 16) }, converted);
                release(handle);
            }
        }
        match (carried, &site.call) {
            (Some(Carried::Array(held)), Some(called)) => match self.ranges.result_class(&called.callee).filter(|&class| leaving(class)).and_then(|class| self.unrawed(held.handle(), class)) {
                Some(converted) => {
                    release(held.into_handle());
                    Some(Carried::Array(CarriedArray::new(converted)))
                }
                None => Some(Carried::Array(held)),
            },
            (other, _) => other,
        }
    }

    fn fields_seen(&self, site: &Site, locals: *const u8) -> bool {
        let mut changed = false;
        for (at, (name, kind)) in site.locals.iter().enumerate() {
            if !matches!(kind, Kind::IntArray(_)) || !self.ranges.rung_trusted(&site.owner.of, name) {
                continue;
            }
            let Some(class) = self.ranges.class(&site.owner.of, name) else { continue };
            let stride = self.ranges.stride(class);
            if stride < 2 {
                continue;
            }
            let values = wholes(read::<i64>(locals, at));
            for residue in 0..stride {
                let held = values.iter().skip(residue as usize).step_by(stride as usize);
                let seen = held.fold(None, |span: Option<(i128, i128)>, &v| Some(span.map_or((v, v), |(lo, hi)| (lo.min(v), hi.max(v)))));
                let Some((least, most)) = seen else { continue };
                let seen = match (i64::try_from(least), i64::try_from(most)) {
                    (Ok(least), Ok(most)) => Interval::between(least, most),
                    _ => Interval::default(),
                };
                changed |= self.ranges.observe_field(class, residue, seen);
            }
        }
        changed
    }

    fn knew_less(&self, site: &Site, unsigned: &Unsigned) -> bool {
        let of = &site.owner.of;
        *unsigned != site.owner.unsigned || site.owner.kinds.iter().any(|(name, &kind)| self.ranges.learned_kind(of, name, kind) != kind)
    }

    fn unsigned_of(&self, of: &str) -> Unsigned {
        let all = self.unsigned.borrow();
        let mut found = all.get(of).cloned().unwrap_or_default();
        for other in all.values() {
            found.fields.extend(other.fields.iter().copied());
        }
        found
    }

    fn run_resumed(&self, ctx: *mut CallState, site: &Site, built: &Continued, locals: *mut u8, carried: Option<Carried>, out: *mut u8) {
        let n = site.locals.len() + usize::from(carried.is_some());
        let mut buf: Vec<u128> = vec![0; n + 1];
        for (i, (name, kind)) in site.locals.iter().enumerate() {
            buf[i] = match (kind, site.width) {
                (Kind::IntArray(_), _) => held_in(read::<i64>(locals, i), built.params[i]) as u64 as u128,
                (Kind::Int, Width::Narrow) if site.owner.unsigned.names.contains(name) => read::<u64>(locals, i) as u128,
                (Kind::Int, Width::Narrow) => read::<i64>(locals, i) as i128 as u128,
                _ => read::<u128>(locals, i),
            };
        }
        match carried {
            Some(Carried::Wide(v)) => buf[n - 1] = v as u128,
            Some(Carried::Array(held)) => buf[n - 1] = held_in(held.into_handle(), built.params[n - 1]) as u64 as u128,
            _ => {}
        }
        let run = unsafe { std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *mut u8) -> i64>(built.entry) };
        run(ctx, buf.as_mut_ptr() as *mut u8);
        if unsafe { (*ctx).status } != 0 {
            return;
        }
        let result = buf[n];
        match (site.expects, site.width) {
            (Kind::Int, Width::Narrow) => {
                let v = match built.width {
                    Width::Narrow => result as u64 as i64 as i128,
                    _ => result as i128,
                };
                match i64::try_from(v) {
                    Ok(small) => write(out, small),
                    Err(_) => carry(ctx, Carried::Wide(v)),
                }
            }
            (Kind::IntArray(to), _) => {
                let made = result as u64 as i64;
                let raw = built.width == Width::Narrow
                    && self.ranges.result_class(&site.owner.of).is_some_and(|class| self.ranges.class_trusted(class) && !self.raw_residues(class).is_empty());
                if raw {
                    carry(ctx, Carried::Array(CarriedArray::new(made)));
                    return;
                }
                match fits_width(made, to) {
                    true => write(out, held_in(made, Kind::IntArray(to))),
                    false => carry(ctx, Carried::Array(CarriedArray::new(made))),
                }
            }
            _ => write(out, result),
        }
    }

    fn carried_value(&self, carried: Carried) -> Value {
        match carried {
            Carried::Wide(v) => whole_number(v),
            Carried::Array(held) => {
                let handle = held.into_handle();
                self.rebuild_result(Kind::IntArray(width_of(handle)), handle)
            }
            Carried::Value(v) => v,
        }
    }

    fn run_big(&self, ctx: *mut CallState, site: &Site, f: *const u8, locals: *mut u8, carried: Option<Carried>, out: *mut u8) {
        let mut handles: Vec<i64> = site
            .locals
            .iter()
            .enumerate()
            .map(|(i, (name, kind))| boxed(self.local_value(locals, i, *kind, site.width, site.owner.unsigned.names.contains(name))))
            .collect();
        if let Some(c) = carried {
            handles.push(boxed(self.carried_value(c)));
        }
        let run = unsafe { std::mem::transmute::<*const u8, extern "C" fn(*mut CallState, *const i64) -> i64>(f) };
        let h = run(ctx, handles.as_ptr());
        if unsafe { (*ctx).status } != 0 {
            return;
        }
        self.deliver(ctx, site, unboxed(h), out);
    }

    fn local_value(&self, locals: *const u8, i: usize, kind: Kind, width: Width, unsigned: bool) -> Value {
        match kind {
            Kind::Int => whole_number(match (width, unsigned) {
                (Width::Wide, _) => read::<i128>(locals, i),
                (Width::Narrow, true) => read::<u64>(locals, i) as i128,
                (Width::Float | Width::Narrow, _) => read::<i64>(locals, i) as i128,
            }),
            Kind::Num => Value::Number(read::<f64>(locals, i)),
            other => self.rebuild_result(other, read::<i64>(locals, i)),
        }
    }

    fn deliver(&self, ctx: *mut CallState, site: &Site, v: Value, out: *mut u8) {
        let fits = match site.expects {
            Kind::Int => match (integer_of(&v), site.width) {
                (Some(n), Width::Wide) => {
                    write(out, n);
                    true
                }
                (Some(n), _) => match i64::try_from(n) {
                    Ok(small) => {
                        write(out, small);
                        true
                    }
                    Err(_) => false,
                },
                (None, _) => false,
            },
            Kind::Num => match v {
                Value::Number(n) => {
                    write(out, n);
                    true
                }
                _ => false,
            },
            Kind::Bool => match v {
                Value::Bool(b) => {
                    write(out, if b { 1.0f64 } else { 0.0 });
                    true
                }
                _ => false,
            },
            Kind::Unit => matches!(v, Value::Void),
            other => match self.value_kind(&v) == Some(other) {
                true => self.marshal_value(&v).map(|slot| write(out, slot)).is_some(),
                false => false,
            },
        };
        if !fits {
            carry(ctx, Carried::Value(v));
        }
    }

    fn continuation(&self, id: usize, site: &Site, target: Target) -> Option<Continued> {
        if let Some(found) = self.conts.borrow().get(&(id, target)) {
            return found.clone();
        }
        let built = match target {
            Target::Wide | Target::Narrow => self.build_resumed(id, site, target),
            Target::Big => self.build_big(id, site),
        };
        self.conts.borrow_mut().insert((id, target), built.clone());
        built
    }

    fn build_resumed(&self, id: usize, site: &Site, target: Target) -> Option<Continued> {
        let width = match target {
            Target::Narrow => Width::Narrow,
            _ => Width::Wide,
        };
        let cut = cut::cut(site, target);
        let of = &site.owner.of;
        let mut kinds: HashMap<String, Kind> = site
            .owner
            .kinds
            .iter()
            .map(|(name, &kind)| (name.clone(), kind))
            .chain(site.locals.iter().cloned())
            .map(|(name, kind)| {
                let learned = self.ranges.learned_kind(of, &name, kind);
                (name, learned)
            })
            .collect();
        if let Some(call) = &site.call {
            kinds.insert(cut::CARRIED.to_string(), self.ranges.learned_result(&call.callee, call.kind));
        }
        let owner = Rc::new(Owner {
            name: site.owner.name.clone(),
            of: of.clone(),
            params: cut.params,
            body: Rc::new(cut.body),
            kinds,
            ret: self.ranges.learned_result(of, site.owner.ret),
            unsigned: match width {
                Width::Narrow => self.unsigned_of(of),
                _ => Unsigned::default(),
            },
        });
        let wide = self.callee_set(width);
        let mut module = self.module.borrow_mut();
        let sig = buffered_signature(&module);
        let symbol = {
            let mut built = self.name_counter.borrow_mut();
            *built += 1;
            let label = match width {
                Width::Narrow => "narrow",
                _ => "wide",
            };
            format!("{}${label}{id}${}", owner.name, *built)
        };
        let func = module.declare_function(&symbol, Linkage::Export, &sig).ok()?;
        let resumed: Vec<Interval> = site.given.iter().copied().chain(site.call.iter().map(|_| Interval::default())).collect();
        let plan = FnPlan {
            given: None,
            name: &owner.name,
            of: &owner.of,
            var_kinds: &owner.kinds,
            ret_kind: owner.ret,
            params: &owner.params,
            body: &owner.body,
            width,
            buffered: true,
            counts_depth: site.enters,
            owner: Some(&owner),
            accumulates: None,
            resumed: &resumed,
        };
        let mut batch = Batch::default();
        let whole = self.whole.borrow();
        let ctx = LowerCtx { wide_ids: Some(&wide), ..self.ctx_with(&whole) };
        let lowered = lower_function(&mut module, &ctx, &plan, func, &mut batch).is_ok();
        batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
        module.finalize_definitions().ok()?;
        let params = param_kinds(&owner).into();
        lowered.then(|| Continued { entry: module.get_finalized_function(func), params, width })
    }

    fn callee_set(&self, width: Width) -> Rc<HashMap<String, FuncId>> {
        let cache = match width {
            Width::Narrow => &self.narrow,
            _ => &self.wide,
        };
        if let Some(set) = cache.borrow().as_ref() {
            return set.clone();
        }
        let set = Rc::new(self.build_callee_set(width));
        *cache.borrow_mut() = Some(set.clone());
        set
    }

    fn build_callee_set(&self, width: Width) -> HashMap<String, FuncId> {
        let owners: Vec<Rc<Owner>> = self.whole.borrow().owners.values().map(|o| Rc::new(self.learned_owner(o, width))).collect();
        let depth = self.limits.call_depth.is_some();
        let mut module = self.module.borrow_mut();
        let generation = {
            let mut built = self.name_counter.borrow_mut();
            *built += 1;
            *built
        };
        let mut wide: HashMap<String, FuncId> = HashMap::new();
        for owner in &owners {
            let given = match width {
                Width::Narrow => self.ranges.parameters(&owner.name),
                _ => Vec::new(),
            };
            let kinds = param_kinds(owner);
            let lends = lent_params(&owner.params, &kinds, &owner.body, &self.lending);
            let sig = signature_at(&module, &kinds, &lends, owner.ret, depth, width, &self.layouts.borrow(), &given);
            if let Ok(id) = module.declare_function(&format!("{}${width:?}${generation}", owner.name), Linkage::Export, &sig) {
                wide.insert(owner.name.clone(), id);
            }
        }
        loop {
            let failed: Vec<String> = owners
                .iter()
                .filter(|o| wide.contains_key(&o.name) && self.lower_in_set(&mut module, o, &wide, width, &mut Batch::default()).is_err())
                .map(|o| o.name.clone())
                .collect();
            if failed.is_empty() {
                break;
            }
            for name in failed {
                wide.remove(&name);
            }
        }
        let mut batch = Batch::default();
        for owner in owners.iter().filter(|o| wide.contains_key(&o.name)) {
            self.lower_in_set(&mut module, owner, &wide, width, &mut batch).expect("a variant that lowered once lowers again");
        }
        let defined = batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).and_then(|()| module.finalize_definitions().map_err(|e| e.to_string()));
        match defined {
            Ok(()) => wide,
            Err(_) => HashMap::new(),
        }
    }

    fn lower_in_set(&self, module: &mut JITModule, owner: &Rc<Owner>, wide: &HashMap<String, FuncId>, width: Width, batch: &mut Batch) -> Result<(), String> {
        let plan = FnPlan {
            given: None,
            name: &owner.name,
            of: &owner.of,
            var_kinds: &owner.kinds,
            ret_kind: owner.ret,
            params: &owner.params,
            body: &owner.body,
            width,
            buffered: false,
            counts_depth: true,
            owner: Some(owner),
            accumulates: None,
            resumed: &[],
        };
        let whole = self.whole.borrow();
        let ctx = LowerCtx { wide_ids: Some(wide), ..self.ctx_with(&whole) };
        lower_function(module, &ctx, &plan, wide[&owner.name], batch)
    }

    fn learned_owner(&self, owner: &Owner, width: Width) -> Owner {
        Owner {
            name: owner.name.clone(),
            of: owner.of.clone(),
            params: owner.params.clone(),
            body: owner.body.clone(),
            kinds: owner.kinds.iter().map(|(name, &kind)| (name.clone(), self.ranges.learned_kind(&owner.of, name, kind))).collect(),
            ret: self.ranges.learned_result(&owner.of, owner.ret),
            unsigned: match width {
                Width::Narrow => self.unsigned_of(&owner.of),
                _ => Unsigned::default(),
            },
        }
    }

    fn build_big(&self, id: usize, site: &Site) -> Option<Continued> {
        let cut = cut::cut(site, Target::Big);
        let annotations = Annotations { params: vec![None; cut.params.len()], returns: None };
        let name = format!("{}$big{id}", site.owner.name);
        let plan = DynPlan { name: &name, owner: None, params: &cut.params, annotations: &annotations, body: &cut.body, bound: &[], specs: None, regions: None };
        let mut module = self.module.borrow_mut();
        let mut batch = Batch::default();
        let defined = {
            let mut pool = self.pool.borrow_mut();
            define_dynamic(&mut module, &self.rt, self.limits, &plan, &mut pool, &self.layouts.borrow(), &mut batch)
        };
        let (_, entry) = defined.ok()?;
        batch.define(&mut module, &mut self.optimizer.borrow_mut(), None).ok()?;
        module.finalize_definitions().ok()?;
        Some(Continued { entry: module.get_finalized_function(entry), params: Rc::from([]), width: Width::Float })
    }
}

#[derive(Clone)]
pub(super) struct Continued {
    entry: *const u8,
    params: Rc<[Kind]>,
    width: Width,
}

fn base_field(ranges: &Ranges, of: &str, base: &Expr, at: &Expr) -> Option<(usize, i64)> {
    match base {
        Expr::Ident(array) => ranges.field_of(of, array, at),
        _ => None,
    }
}

fn never_below_zero(unsigned: &Unsigned, site: &Site, locals: *const u8) -> bool {
    site.locals
        .iter()
        .enumerate()
        .filter(|(_, (name, kind))| *kind == Kind::Int && unsigned.names.contains(name) && !site.owner.unsigned.names.contains(name))
        .all(|(i, _)| read::<i64>(locals, i) >= 0)
}

fn held_as(built: &Continued, site: &Site, locals: *const u8, carried: Option<&Carried>) -> bool {
    let fits = |handle: i64, want: Kind| match want {
        Kind::IntArray(to) => fits_width(handle, to),
        _ => false,
    };
    let locals_fit = site
        .locals
        .iter()
        .enumerate()
        .filter(|(_, (_, kind))| matches!(kind, Kind::IntArray(_)))
        .all(|(i, _)| fits(read::<i64>(locals, i), built.params[i]));
    match carried {
        Some(Carried::Array(held)) => locals_fit && fits(held.handle(), built.params[site.locals.len()]),
        _ => locals_fit,
    }
}

fn held_in(handle: i64, want: Kind) -> i64 {
    match want {
        Kind::IntArray(to) => into_width(handle, to).expect("the array was checked to fit before it was handed over"),
        _ => handle,
    }
}

pub(super) fn finish(planned: Planned, module: &JITModule) -> Whole {
    let mut whole = planned.whole;
    for (name, entry) in planned.entries {
        let owner = &whole.owners[&name];
        let found = WholeEntry { entry: module.get_finalized_function(entry), params: param_kinds(owner), ret: owner.ret };
        whole.entries.insert(name, found);
    }
    whole
}

fn accumulating(owner: &Owner) -> Option<(Op, Rc<Owner>)> {
    let holds_an_array = owner.params.iter().any(|p| owner.kinds.get(p).is_some_and(|&k| super::is_buffer(k)));
    if owner.name != owner.of || holds_an_array {
        return None;
    }
    let function = accumulate::Function { name: &owner.of, params: &owner.params, kinds: &owner.kinds };
    let op = function.accumulator(&owner.body, owner.ret)?;
    let mut kinds = owner.kinds.clone();
    kinds.insert(accumulate::ACC.to_string(), Kind::Int);
    let lowering = Owner {
        name: owner.name.clone(),
        of: owner.of.clone(),
        params: owner.params.clone(),
        body: Rc::new(accumulate::accumulated(&owner.body, op)),
        kinds,
        ret: owner.ret,
        unsigned: owner.unsigned.clone(),
    };
    Some((op, Rc::new(lowering)))
}

pub(super) fn param_kinds(owner: &Owner) -> Vec<Kind> {
    owner.params.iter().map(|p| owner.kinds.get(p).copied().unwrap_or(Kind::Num)).collect()
}

fn settled(candidates: &[Candidate], planned: &HashMap<String, Rc<Owner>>, mut ok: HashSet<String>) -> HashSet<String> {
    loop {
        let drop: Vec<String> = ok
            .iter()
            .filter(|name| {
                candidates
                    .iter()
                    .find(|c| &c.name == *name)
                    .is_some_and(|c| c.callees.iter().any(|callee| planned.contains_key(callee) && !ok.contains(callee)))
            })
            .cloned()
            .collect();
        if drop.is_empty() {
            return ok;
        }
        for name in drop {
            ok.remove(&name);
        }
    }
}

extern "C" fn resume(ctx: *mut CallState, site: i64, locals: *mut u8, out: *mut u8) -> i64 {
    let jit = unsafe { &*(*ctx).jit };
    jit.resume(ctx, site as usize, locals, out);
    0
}

extern "C" fn settle(ctx: *mut CallState, out: *mut u8) -> i64 {
    let state = unsafe { &mut *ctx };
    state.status = 0;
    let jit = unsafe { &*state.jit };
    jit.resume(ctx, state.pending as usize, state.spill, out);
    0
}

pub(crate) fn resume_symbols() -> Vec<RtSym> {
    vec![
        RtSym { name: "acord_resume", ptr: resume as *const u8, int_params: 4, float_params: 0, returns_int: true },
        RtSym { name: "acord_settle", ptr: settle as *const u8, int_params: 2, float_params: 0, returns_int: true },
    ]
}

const RAW_RECORDS: &str = "fn run(n) {\n    let state = map(range(0, 4), |k| 0)\n    let s = 0\n    while (s < n) {\n        state[(s % 2) * 2 + 1] = state[(s % 2) * 2 + 1] + 1\n        s = s + 1\n    }\n    return state[1]\n}";

fn widened_from_raw(src: &str) -> Result<Option<Vec<i128>>, String> {
    let program = acord_core::interp::parse_program(src).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let class = built.ranges.class("run", "state").ok_or("state has no class")?;
    built.unsigned.borrow_mut().entry("run".to_string()).or_default().fields.insert((class, 1));
    let raw = from_wholes(&[3, -5, 4, 7], Stored::I64);
    let widened = built.unrawed(raw, class).map(wholes);
    release(raw);
    Ok(widened)
}

fn raw_bits_widen_to(src: &str, what: &str) -> Result<(), String> {
    let got = widened_from_raw(src);
    let wanted = vec![3, (1i128 << 64) - 5, 4, 7];
    match got == Ok(Some(wanted)) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(Some([3, 2^64 - 5, 4, 7]))")),
    }
}

#[sapling::seed(unrawed)]
fn an_unsigned_field_held_as_raw_bits_widens_to_its_true_value() -> Result<(), String> {
    raw_bits_widen_to(RAW_RECORDS, "records of two fields, the second unsigned and holding 2^64 - 5 as raw bits")
}

#[sapling::breaks(an_unsigned_field_held_as_raw_bits_widens_to_its_true_value)]
fn records_a_builtin_also_grows_are_never_held_raw() -> Result<(), String> {
    raw_bits_widen_to(&RAW_RECORDS.replace("        s = s + 1\n", "        state = push(state, 0)\n        s = s + 1\n"), "the same records also pushed onto")
}

const SMALL_TAPS: &str = "enable i64\nfn scaled(taps, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        if (s < 0) { return s }\n        s = s + taps[i % 4] * 1000\n        i = i + 1\n    }\n    return s\n}\nfn run(n) {\n    let taps = [3, 7, 200, 255]\n    let other = [1, 2, 3, 4]\n    return scaled(taps, n) + scaled(other, n)\n}\nrun(1)";

fn let_in_at_the_door(element: f64) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(SMALL_TAPS).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    Ok(built.elements_held("scaled", 0, &Value::Array(vec![Value::Number(element), Value::Number(1.0)])))
}

fn turned_away(element: f64, what: &str) -> Result<(), String> {
    let got = let_in_at_the_door(element);
    match got == Ok(false) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(false), the array turned away from the whole-number code")),
    }
}

#[sapling::seed(elements_held)]
fn an_array_from_outside_holding_a_value_past_its_class_is_turned_away() -> Result<(), String> {
    turned_away(4611686018427387904.0, "taps[0] = 2^62, where every caller's taps hold 0 to 255")
}

#[sapling::breaks(an_array_from_outside_holding_a_value_past_its_class_is_turned_away)]
fn an_array_from_outside_holding_values_its_class_holds_is_let_in() -> Result<(), String> {
    turned_away(200.0, "taps[0] = 200, where every caller's taps hold 0 to 255")
}

const PICKED: &str = "enable i64\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn picked(w, i) {\n    if (i < 0) { return none() }\n    return w[i % 4]\n}\nfn caller(i) {\n    return picked(map(range(0, 4), |k| k + 1), i)\n}\ncaller(1)";

fn length_let_in(given: usize) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(PICKED).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let w = Value::Array((1..=given).map(|k| Value::Number(k as f64)).collect());
    Ok(built.lengths_held(built.ranges.parameter_class("picked", 0), &w))
}

fn length_turned_away(given: usize, what: &str) -> Result<(), String> {
    let got = length_let_in(given);
    match got == Ok(false) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(false), the array turned away from the whole-number code")),
    }
}

#[sapling::seed(lengths_held)]
fn an_array_from_outside_of_another_length_than_its_class_is_turned_away() -> Result<(), String> {
    length_turned_away(3, "w of 3 elements, where every caller's w holds 4")
}

#[sapling::breaks(an_array_from_outside_of_another_length_than_its_class_is_turned_away)]
fn an_array_from_outside_of_its_class_length_is_let_in() -> Result<(), String> {
    length_turned_away(4, "w of 4 elements, where every caller's w holds 4")
}

fn run_past_the_door(given: usize) -> Result<Result<String, String>, String> {
    let program = acord_core::interp::parse_program(PICKED).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let mut interp = Interpreter::new();
    interp.exec(PICKED).map_err(|e| format!("{e:?}"))?;
    let args = [Value::Array((1..=given).map(|k| Value::Number(k as f64)).collect()), Value::Number(1.0)];
    let target = built.whole_target("picked", &args).ok_or("picked has an integer build")?;
    let whole = built.whole_args(&target, &args).ok_or("w and i fit the integer build")?;
    Ok(built.run_whole(&mut interp, 0, &target, whole).map(|v| v.display()))
}

fn refused_past_the_door(given: usize, what: &str) -> Result<(), String> {
    let wanted = "an array of length 3 reached code compiled for arrays of length 4".to_string();
    let got = run_past_the_door(given);
    match got == Ok(Err(wanted.clone())) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(Err({wanted:?}))")),
    }
}

#[sapling::seed(run_whole)]
fn an_array_of_another_length_than_its_class_handed_straight_to_compiled_code_is_an_error() -> Result<(), String> {
    refused_past_the_door(3, "picked's integer build run directly on a w of 3 elements")
}

#[sapling::breaks(an_array_of_another_length_than_its_class_handed_straight_to_compiled_code_is_an_error)]
fn an_array_of_its_class_length_handed_straight_to_compiled_code_runs() -> Result<(), String> {
    refused_past_the_door(4, "picked's integer build run directly on a w of 4 elements")
}

const SCALED_ELEMENTS: &str = "enable i64\nfn scaled(xs, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + xs[i] * 3\n        i = i + 1\n    }\n    return s\n}\nfn caller(v) {\n    let n = 3\n    return scaled([v, v + 1, v * 2], n)\n}\n";

fn entry_replaced_by(v: &str) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(SCALED_ELEMENTS).map_err(|d| d.message)?;
    let built = Rc::new(Decomposer::build(program, acord_core::interp::limits::Limits::default())?);
    let entry_of_scaled = |jit: &Decomposer| jit.whole.borrow().entries.iter().find(|(name, _)| name.starts_with("scaled<")).map(|(_, e)| e.entry as usize);
    let before = entry_of_scaled(&built).ok_or("scaled has an integer build")?;
    let mut interp = Interpreter::new();
    interp.exec(SCALED_ELEMENTS).map_err(|e| format!("{e:?}"))?;
    interp.set_compiled_dispatch(built.clone());
    interp.eval(&format!("caller({v})")).map_err(|e| format!("{e:?}"))?;
    let after = entry_of_scaled(&built).ok_or("scaled keeps an integer build")?;
    Ok(before != after)
}

fn rebuilt(v: &str, what: &str) -> Result<(), String> {
    let got = entry_replaced_by(v);
    match got == Ok(true) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted Ok(true), scaled's integer build replaced")),
    }
}

#[sapling::seed(rebuild_whole)]
fn an_element_past_32_bits_rebuilds_the_integer_code_without_its_check() -> Result<(), String> {
    rebuilt("1099511627776", "caller(2^40), so xs[0] passes 32 bits")
}

#[sapling::breaks(an_element_past_32_bits_rebuilds_the_integer_code_without_its_check)]
fn elements_within_32_bits_keep_the_first_integer_code() -> Result<(), String> {
    rebuilt("4", "caller(4), so every element fits 32 bits")
}

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use cranelift_codegen::Context;
use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::InstBuilder;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::inline::{Inline, InlineCommand};
use cranelift_codegen::ir::{Endianness, ExternalName, FuncRef, Function, Inst, InstructionData, Opcode, Type, Value};
use cranelift_codegen::isa::TargetIsa;

use super::promote::promote_stack_slots;
use super::share::{Inlined, Overlaps, share_stack_slots, without_dead_slots};
use super::decided::decide;
use super::assumed::{assumption, never_reached, strip_assumptions};
use super::edges::{drop_unread_params, pass_known_constants, settle_constant_params, share_splits};
use super::folded::fold_constants;
use super::widened::widen_extended_loads;
use super::constants::{direct_calls, fold_constant_loads, pointed_functions, Constants};
use super::sums::split_sums;
use super::fallthrough::continue_loops_in_place;
use super::choices::select_choices;
use super::copies::{expand_small_compares, expand_small_copies, plain_library_calls};
use super::forward::forward_slot_values;
use super::held::{NoAlias, hold_loop_memory};
use super::ranges::prove_ranges;
use super::thread::thread;
use super::merge::merge_straight_blocks;
use super::peel::peel_counted_loops;
use super::shared::Shared;
use super::live::without_dead_names;

pub const CALLEE_LIMIT: usize = 240;
pub const ALWAYS_LIMIT: usize = 960;
const CALLER_LIMIT: usize = 12000;
const SHRUNK_BY_CONSTANTS: usize = 2;

pub struct Unit {
    pub id: u32,
    pub func: Function,
    pub limit: usize,
    pub overlaps: Overlaps,
    pub no_alias: Vec<NoAlias>,
    pub shareable: bool,
}

const RANGE_ROUNDS: usize = 3;

pub struct Body {
    pub(crate) func: Function,
    pub(crate) overlaps: Overlaps,
    pub(crate) limit: usize,
    pub(crate) calls_itself: bool,
}

pub type Watch<'w> = dyn FnMut(u32, &str, &Function) + 'w;

type Fold = (&'static str, fn(&mut Function) -> usize);

const FOLDS: [Fold; 10] = [
    ("fold constants", fold_constants),
    ("plain library calls", plain_library_calls),
    ("expand small copies", expand_small_copies),
    ("expand small compares", expand_small_compares),
    ("pass known constants", pass_known_constants),
    ("settle constant params", settle_constant_params),
    ("share splits", share_splits),
    ("select choices", select_choices),
    ("merge straight blocks", merge_straight_blocks),
    ("thread", thread),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hold {
    Always,
    WhileNeeded,
}

#[derive(Default)]
struct Holders {
    count: HashMap<u32, usize>,
    carried: HashMap<u32, Vec<u32>>,
}

fn references(func: &Function, constants: &Constants) -> Vec<u32> {
    let mut ids = referenced_ids(func);
    ids.extend(pointed_functions(func, constants));
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl Holders {
    fn holding(&mut self, ids: &[u32]) {
        for &id in ids {
            *self.count.entry(id).or_default() += 1;
        }
    }

    fn finished(&mut self, id: u32, own: &[u32], bodies: &mut HashMap<u32, Body>, constants: &Constants) {
        if let Some(body) = bodies.get(&id) {
            match self.count.get(&id).copied().unwrap_or(0) {
                0 => {
                    bodies.remove(&id);
                }
                _ => {
                    let carried: Vec<u32> = references(&body.func, constants).into_iter().filter(|&callee| callee != id).collect();
                    self.holding(&carried);
                    self.carried.insert(id, carried);
                }
            }
        }
        let mut released: Vec<u32> = own.to_vec();
        while let Some(callee) = released.pop() {
            let count = self.count.get_mut(&callee).expect("a reference let go of was counted");
            *count -= 1;
            if *count == 0
                && let Some(carried) = self.carried.remove(&callee)
            {
                bodies.remove(&callee);
                released.extend(carried);
            }
        }
    }
}

pub fn inline_bottom_up(
    units: &mut [Unit],
    isa: &dyn TargetIsa,
    bodies: &mut HashMap<u32, Body>,
    hold: Hold,
    constants: &Constants,
    shared: Option<Shared<'_>>,
    watch: &mut Watch<'_>,
) {
    assert_eq!(
        isa.endianness(),
        Endianness::Little,
        "stack slot promotion joins and splits bytes in little-endian order"
    );
    let index: HashMap<u32, usize> = units.iter().enumerate().map(|(at, unit)| (unit.id, at)).collect();
    let calls: Vec<Vec<usize>> = units.iter().map(|unit| callees(&unit.func, &index, constants)).collect();
    let mut holders = Holders::default();
    let held: Vec<Vec<u32>> = match hold {
        Hold::Always => Vec::new(),
        Hold::WhileNeeded => units.iter().map(|unit| references(&unit.func, constants)).collect(),
    };
    for ids in &held {
        holders.holding(ids);
    }
    let mut keys: HashMap<u32, Option<u128>> = HashMap::new();
    for at in post_order(&calls) {
        let id = units[at].id;
        let key = shared.and_then(|shared| shared.key(&units[at], &keys, bodies, constants));
        keys.insert(id, key);
        let kept = shared.filter(|_| units[at].shareable).zip(key);
        match kept.and_then(|(shared, key)| shared.found(key, id)) {
            Some(found) => {
                if let Some(body) = found.body {
                    bodies.insert(id, body);
                }
                units[at].func = found.func;
            }
            None => optimize_unit(&mut units[at], isa, bodies, constants, kept, watch),
        }
        if hold == Hold::WhileNeeded {
            holders.finished(id, &held[at], bodies, constants);
        }
    }
}

fn optimize_unit(unit: &mut Unit, isa: &dyn TargetIsa, bodies: &mut HashMap<u32, Body>, constants: &Constants, kept: Option<(Shared<'_>, u128)>, watch: &mut Watch<'_>) {
    let id = unit.id;
    let func = std::mem::replace(&mut unit.func, Function::new());
    watch(id, "start", &func);
    let budget = CALLER_LIMIT.saturating_sub(size(&func));
    let mut context = Context::for_function(func);
    let own_insts = context.func.dfg.num_insts();
    let mut inliner = Inliner { bodies, budget, copies: Vec::new(), own_insts, isa };
    context.inline(&mut inliner).expect("a function of the unit takes its callees' bodies");
    watch(id, "inline", &context.func);
    merge_straight_blocks(&mut context.func);
    watch(id, "merge straight blocks", &context.func);
    if thread(&mut context.func) > 0 {
        context.compute_cfg();
        context.compute_domtree();
        context.eliminate_unreachable_code(isa).expect("a threaded function drops the blocks it no longer reaches");
    }
    watch(id, "thread", &context.func);
    let no_alias = &unit.no_alias;
    if tidy(&mut context, isa, id, no_alias, constants, watch) > 0 {
        inliner.own_insts = 0;
        context.inline(&mut inliner).expect("a function of the unit takes the callees it now calls directly");
        watch(id, "inline", &context.func);
        tidy(&mut context, isa, id, no_alias, constants, watch);
    }
    let copies: Vec<Inlined<'_>> = inliner
        .copies
        .iter()
        .map(|&Placed { first, callee, within_inlined_code }| {
            let body = &bodies[&callee];
            Inlined { first, slots: body.func.sized_stack_slots.len() as u32, overlaps: &body.overlaps, within_inlined_code }
        })
        .collect();
    let mut overlaps = unit.overlaps.with_inlined(&copies);
    if let Some(peeled) = peel_counted_loops(&mut context.func) {
        watch(id, "peel counted loops", &context.func);
        tidy(&mut context, isa, id, no_alias, constants, watch);
        if peeled.headers.iter().any(|&header| context.func.layout.is_block_inserted(header)) {
            context.func = peeled.before;
        }
    }
    if decide(&mut context.func) > 0 {
        context.compute_cfg();
        context.compute_domtree();
        context.eliminate_unreachable_code(isa).expect("a decided function drops the blocks it no longer reaches");
    }
    watch(id, "decide", &context.func);
    share_stack_slots(&mut context.func, &mut overlaps);
    watch(id, "share stack slots", &context.func);
    let mut func = context.func;
    let limit = unit.limit;
    if limit > 0 && size(&func) <= limit * SHRUNK_BY_CONSTANTS {
        let calls_itself = referenced_ids(&func).contains(&id);
        let (body, overlaps) = without_dead_slots(&func, &overlaps);
        bodies.insert(id, Body { func: without_dead_names(&body), overlaps, limit, calls_itself });
    }
    if strip_assumptions(&mut func) > 0 {
        watch(id, "strip assumptions", &func);
    }
    drop_unread_params(&mut func);
    watch(id, "drop unread params", &func);
    if split_sums(&mut func) > 0 {
        watch(id, "split sums", &func);
    }
    if continue_loops_in_place(&mut func) > 0 {
        watch(id, "continue loops in place", &func);
    }
    let func = without_dead_names(&func);
    if let Some((shared, key)) = kept {
        shared.keep(key, &func, bodies.get(&id));
    }
    unit.func = func;
}

fn optimize(context: &mut Context, isa: &dyn TargetIsa, failure: &str) {
    context.cfg.clear();
    context.domtree.clear();
    context.optimize(isa, &mut ControlPlane::default()).expect(failure);
}

fn tidy(context: &mut Context, isa: &dyn TargetIsa, id: u32, no_alias: &[NoAlias], constants: &Constants, watch: &mut Watch<'_>) -> usize {
    let mut made_direct = 0;
    promote_stack_slots(&mut context.func);
    watch(id, "promote stack slots", &context.func);
    optimize(context, isa, "a function of the unit optimizes");
    watch(id, "optimize", &context.func);
    if promote_stack_slots(&mut context.func) > 0 {
        watch(id, "promote stack slots", &context.func);
        optimize(context, isa, "a function of the unit optimizes");
        watch(id, "optimize", &context.func);
    }
    loop {
        let mut changed = 0;
        for (pass, run) in FOLDS {
            changed += run(&mut context.func);
            watch(id, pass, &context.func);
        }
        changed += fold_constant_loads(&mut context.func, constants);
        watch(id, "fold constant loads", &context.func);
        let direct = direct_calls(&mut context.func);
        watch(id, "direct calls", &context.func);
        made_direct += direct;
        changed += direct;
        if changed == 0 {
            break;
        }
        optimize(context, isa, "a folded function optimizes");
        watch(id, "optimize", &context.func);
    }
    if forward_slot_values(&mut context.func) > 0 {
        watch(id, "forward slot values", &context.func);
        optimize(context, isa, "a function with forwarded slot values optimizes");
        watch(id, "optimize", &context.func);
    }
    if hold_loop_memory(&mut context.func, no_alias) > 0 {
        watch(id, "hold loop memory", &context.func);
        promote_stack_slots(&mut context.func);
        watch(id, "promote stack slots", &context.func);
        optimize(context, isa, "a function holding loop memory in registers optimizes");
        watch(id, "optimize", &context.func);
    }
    for _ in 0..RANGE_ROUNDS {
        if prove_ranges(&mut context.func) == 0 {
            break;
        }
        watch(id, "prove ranges", &context.func);
        context.compute_cfg();
        context.compute_domtree();
        context.eliminate_unreachable_code(isa).expect("a function with proved ranges drops the blocks it no longer reaches");
        optimize(context, isa, "a function with proved ranges optimizes");
        watch(id, "optimize", &context.func);
    }
    if widen_extended_loads(&mut context.func) > 0 {
        watch(id, "widen extended loads", &context.func);
    }
    made_direct
}

struct Inliner<'a> {
    bodies: &'a HashMap<u32, Body>,
    budget: usize,
    copies: Vec<Placed>,
    own_insts: usize,
    isa: &'a dyn TargetIsa,
}

struct Placed {
    first: u32,
    callee: u32,
    within_inlined_code: bool,
}

impl Inline for Inliner<'_> {
    fn inline(
        &mut self,
        caller: &Function,
        call: Inst,
        _opcode: Opcode,
        callee: FuncRef,
        args: &[Value],
    ) -> InlineCommand<'_> {
        let Some((id, body)) = user_id(caller, callee).and_then(|id| Some((id, self.bodies.get(&id)?)))
        else {
            return InlineCommand::KeepCall;
        };
        let mut cost = size(&body.func);
        if cost > body.limit {
            let passed: Vec<Option<i64>> = args.iter().map(|&arg| integer_constant(caller, arg)).collect();
            if passed.iter().all(Option::is_none) {
                return InlineCommand::KeepCall;
            }
            let whole = cost;
            cost = size(&specialized(&body.func, &passed, self.isa));
            if cost == whole || cost > body.limit * SHRUNK_BY_CONSTANTS {
                return InlineCommand::KeepCall;
            }
        }
        if cost > self.budget {
            return InlineCommand::KeepCall;
        }
        self.budget -= cost;
        self.copies.push(Placed { first: caller.sized_stack_slots.len() as u32, callee: id, within_inlined_code: call.as_u32() as usize >= self.own_insts });
        InlineCommand::Inline { callee: Cow::Borrowed(&body.func), visit_callee: !body.calls_itself }
    }
}

fn integer_constant(func: &Function, value: Value) -> Option<i64> {
    let inst = func.dfg.value_def(func.dfg.resolve_aliases(value)).inst()?;
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn specialized(body: &Function, passed: &[Option<i64>], isa: &dyn TargetIsa) -> Function {
    let mut func = body.clone();
    let entry = func.layout.entry_block().expect("a body has an entry block");
    let anchor = func.layout.first_inst(entry).expect("a body's entry block has instructions");
    let params: Vec<Value> = func.dfg.block_params(entry).to_vec();
    for (at, (&param, &constant)) in params.iter().zip(passed).enumerate().rev() {
        let Some(constant) = constant else { continue };
        let ty = func.dfg.value_type(param);
        let made = FuncCursor::new(&mut func).at_inst(anchor).ins().iconst(ty, constant);
        func.dfg.remove_block_param(param);
        func.dfg.change_to_alias(param, made);
        func.signature.params.remove(at);
    }
    let mut context = Context::for_function(func);
    optimize(&mut context, isa, "a body with its constant arguments optimizes");
    if decide(&mut context.func) > 0 {
        context.compute_cfg();
        context.compute_domtree();
        context.eliminate_unreachable_code(isa).expect("a specialized body drops the blocks it no longer reaches");
    }
    context.func
}

fn callee_index(func: &Function, callee: FuncRef, index: &HashMap<u32, usize>) -> Option<usize> {
    index.get(&user_id(func, callee)?).copied()
}

fn user_id(func: &Function, func_ref: FuncRef) -> Option<u32> {
    let ExternalName::User(name) = func.dfg.ext_funcs[func_ref].name else { return None };
    let name = &func.params.user_named_funcs()[name];
    (name.namespace == 0).then_some(name.index)
}

pub fn referenced_ids(func: &Function) -> Vec<u32> {
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| match func.dfg.insts[inst] {
            InstructionData::Call { func_ref, .. }
            | InstructionData::FuncAddr { func_ref, .. }
            | InstructionData::TryCall { func_ref, .. } => user_id(func, func_ref),
            _ => None,
        })
        .collect()
}

fn callees(func: &Function, index: &HashMap<u32, usize>, constants: &Constants) -> Vec<usize> {
    let called = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| match func.dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } | InstructionData::TryCall { func_ref, .. } => callee_index(func, func_ref, index),
            _ => None,
        });
    let pointed = pointed_functions(func, constants).into_iter().filter_map(|id| index.get(&id).copied());
    called.chain(pointed).collect()
}

fn post_order(calls: &[Vec<usize>]) -> Vec<usize> {
    let mut order = Vec::with_capacity(calls.len());
    let mut visited = vec![false; calls.len()];
    for root in 0..calls.len() {
        if visited[root] {
            continue;
        }
        visited[root] = true;
        let mut stack = vec![(root, 0)];
        while let Some((node, next)) = stack.pop() {
            match calls[node].get(next) {
                Some(&child) => {
                    stack.push((node, next + 1));
                    if !visited[child] {
                        visited[child] = true;
                        stack.push((child, 0));
                    }
                }
                None => order.push(node),
            }
        }
    }
    order
}

fn constant_made(func: &Function, inst: Inst) -> Option<(Opcode, Type, i64, i64)> {
    let ty = func.dfg.ctrl_typevar(inst);
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode, imm } => Some((opcode, ty, imm.bits(), 0)),
        InstructionData::UnaryIeee32 { opcode, imm } => Some((opcode, ty, i64::from(imm.bits()), 0)),
        InstructionData::UnaryIeee64 { opcode, imm } => Some((opcode, ty, imm.bits() as i64, 0)),
        InstructionData::UnaryConst { opcode, constant_handle } => Some((opcode, ty, i64::from(constant_handle.as_u32()), 0)),
        InstructionData::StackAddr { opcode: opcode @ Opcode::StackAddr, stack_slot, offset } => {
            Some((opcode, ty, i64::from(stack_slot.as_u32()), i64::from(i32::from(offset))))
        }
        _ => None,
    }
}

fn size(func: &Function) -> usize {
    let mut constants: HashSet<(Opcode, Type, i64, i64)> = HashSet::default();
    func.layout
        .blocks()
        .filter(|&block| !never_reached(func, block))
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| !matches!(func.dfg.insts[inst].opcode(), Opcode::Nop | Opcode::Jump) && !assumption(func, inst))
        .filter(|&inst| constant_made(func, inst).is_none_or(|made| constants.insert(made)))
        .count()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::dominator_tree::DominatorTree;
    use cranelift_codegen::flowgraph::ControlFlowGraph;
    use cranelift_codegen::loop_analysis::LoopAnalysis;
    use cranelift_codegen::ir::{ExternalName, Function, GlobalValueData, InstructionData, Opcode, StackSlot, UserFuncName};
    use cranelift_codegen::settings::{self, Configurable};
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::{Body, CALLEE_LIMIT, Hold, Unit, Watch, inline_bottom_up};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn parsed_units(text: &str, limits: &[usize]) -> Vec<Unit> {
        cranelift_reader::parse_functions(text)
            .expect("the test's CLIF parses")
            .into_iter()
            .zip(limits)
            .map(|(func, &limit)| {
                let UserFuncName::User(name) = &func.name else { panic!("a user-named test function") };
                Unit { id: name.index, func, limit, overlaps: crate::Overlaps::default(), no_alias: Vec::new(), shareable: true }
            })
            .collect()
    }

    fn calls(func: &Function) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Call)
            .count()
    }

    fn run(units: &[Unit], name: &str, arg: i64) -> i64 {
        let mut store = FunctionStore::default();
        for unit in units {
            store.add(unit.func.name.to_string(), &unit.func);
        }
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name(name, &[DataValue::I64(arg)]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn inlined(units: Vec<Unit>) -> Vec<Unit> {
        inlined_reading(units, &mut HashMap::new(), &Default::default())
    }

    fn inlined_with(units: Vec<Unit>, bodies: &mut HashMap<u32, Body>) -> Vec<Unit> {
        inlined_watching(units, bodies, Hold::Always, &Default::default(), &mut |_, _, _| {})
    }

    fn inlined_reading(units: Vec<Unit>, bodies: &mut HashMap<u32, Body>, constants: &crate::Constants) -> Vec<Unit> {
        inlined_watching(units, bodies, Hold::WhileNeeded, constants, &mut |_, _, _| {})
    }

    fn inlined_watching(mut units: Vec<Unit>, bodies: &mut HashMap<u32, Body>, hold: Hold, constants: &crate::Constants, watch: &mut Watch<'_>) -> Vec<Unit> {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("opt_level is a Cranelift setting");
        let flags = settings::Flags::new(flags);
        let isa = cranelift_native::builder().expect("a host ISA").finish(flags.clone()).expect("the host ISA builds");
        inline_bottom_up(&mut units, &*isa, bodies, hold, constants, None, watch);
        for unit in &units {
            cranelift_codegen::verify_function(&unit.func, &flags).expect("every function passes the verifier after inlining");
        }
        units
    }

    fn loops(func: &Function) -> usize {
        let cfg = ControlFlowGraph::with_function(func);
        let domtree = DominatorTree::with_function(func, &cfg);
        let mut analysis = LoopAnalysis::new();
        analysis.compute(func, &cfg, &domtree);
        analysis.loops().count()
    }

    fn summed_up_to(bound: &str) -> String {
        format!(
            "
function u0:30(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    v10 = iconst.i64 4
    jump block1(v1, v0)

block1(v2: i64, v3: i64):
    v5 = icmp slt v2, {bound}
    brif v5, block2, block3

block2:
    v6 = imul v2, v0
    v7 = iadd v3, v6
    v8 = iconst.i64 1
    v9 = iadd v2, v8
    jump block1(v9, v7)

block3:
    return v3
}}
"
        )
    }

    const BOUNDED_AND_CHECKED: &str = "
function u0:30(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v10 = iconst.i64 4
    jump block1(v1, v0)

block1(v2: i64, v3: i64):
    v5 = icmp slt v2, v0
    brif v5, block2, block3

block2:
    v11 = icmp ult v2, v10
    brif v11, block4, block5

block5 cold:
    v12 = iconst.i64 -1
    return v12

block4:
    v6 = imul v2, v0
    v7 = iadd v3, v6
    v8 = iconst.i64 1
    v9 = iadd v2, v8
    jump block1(v9, v7)

block3:
    return v3
}
";

    #[test]
    fn a_loop_of_known_count_comes_out_straight_and_one_bounded_by_its_argument_stays_a_loop() {
        let counted = inlined(parsed_units(&summed_up_to("v10"), &[CALLEE_LIMIT]));
        is(
            (loops(&counted[0].func), run(&counted, "u0:30", 5), run(&counted, "u0:30", -3)),
            (0, 35, -21),
            "the loop of four passes",
        )
        .expect("a loop of four passes is copied out until its test folds, leaving no loop, and its answers are unchanged");
        let bounded = inlined(parsed_units(&summed_up_to("v0"), &[CALLEE_LIMIT]));
        is(
            (loops(&bounded[0].func), run(&bounded, "u0:30", 5), run(&bounded, "u0:30", -3)),
            (1, 55, -3),
            "the loop bounded by the argument",
        )
        .expect("a loop whose count is the argument stays a loop, and its answers are unchanged");
        let checked = inlined(parsed_units(BOUNDED_AND_CHECKED, &[CALLEE_LIMIT]));
        is(
            (loops(&checked[0].func), run(&checked, "u0:30", 3), run(&checked, "u0:30", -3)),
            (1, 12, -3),
            "the loop bounded by the argument and checked against four",
        )
        .expect("a check that leaves for a cold block after four passes is a limit, not the loop's count, so the loop stays a loop");
    }

    fn filled_until(test: &str) -> String {
        format!(
            "
function u0:30(i64) -> i64 {{
    ss0 = explicit_slot 32

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 32
    v3 = iadd v1, v2
    v4 = iconst.i64 0
    jump block1(v1, v4)

block1(v5: i64, v6: i64):
    v7 = icmp {test} v5, v3
    brif v7, block3, block2

block2:
    store v0, v5
    v8 = iconst.i64 8
    v9 = iadd v5, v8
    v10 = iconst.i64 1
    v11 = iadd v6, v10
    jump block1(v9, v11)

block3:
    v12 = load.i64 v1+24
    v13 = iadd v12, v6
    return v13
}}
"
        )
    }

    #[test]
    fn a_pointer_stepping_to_a_fixed_distance_from_its_start_is_counted_by_equality_and_not_by_order() {
        let equal = inlined(parsed_units(&filled_until("eq"), &[CALLEE_LIMIT]));
        is((loops(&equal[0].func), run(&equal, "u0:30", 5)), (0, 9), "the pointer tested for equality with its end")
            .expect("a pointer that reaches its end after four steps of eight bytes is copied out until no loop is left");
        let ordered = inlined(parsed_units(&filled_until("uge"), &[CALLEE_LIMIT]));
        is((loops(&ordered[0].func), run(&ordered, "u0:30", 5)), (1, 9), "the pointer compared in order with its end")
            .expect("an ordered test of an address against another can wrap around, so it is not counted");
    }

    const TWICE: &str = "
function u0:0(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = colocated u0:1 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    v2 = call fn0(v1)
    return v2
}

function u0:1(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 3
    v2 = imul v0, v1
    return v2
}
";

    #[test]
    fn a_small_callee_is_inlined_and_one_its_limit_forbids_stays_a_call() {
        let units = inlined(parsed_units(TWICE, &[CALLEE_LIMIT, CALLEE_LIMIT]));
        is((calls(&units[0].func), run(&units, "u0:0", 2)), (0, 18), "a caller of a small callee")
            .expect("both calls take the callee's body and the result is unchanged");

        let units = inlined(parsed_units(TWICE, &[CALLEE_LIMIT, 0]));
        is((calls(&units[0].func), run(&units, "u0:0", 2)), (2, 18), "a caller of a callee with no room to inline")
            .expect("a callee whose limit is zero stays a call, with the same result");
    }

    fn chosen_by(flag: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:1 sig0

block0(v0: i64):
    v1 = iconst.i64 1
    v2 = call fn0({flag}, v0)
    return v2
}}

function u0:1(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp eq v0, v2
    brif v3, block1, block2

block1:
    v10 = iadd v1, v1
    v11 = imul v10, v1
    v12 = imul v11, v1
    v13 = imul v12, v1
    v14 = imul v13, v1
    v15 = imul v14, v1
    v16 = imul v15, v1
    v17 = imul v16, v1
    v18 = imul v17, v1
    v19 = imul v18, v1
    v20 = imul v19, v1
    v21 = imul v20, v1
    v22 = imul v21, v1
    return v22

block2:
    v30 = iadd v1, v1
    return v30
}}
"
        )
    }

    #[test]
    fn a_callee_over_its_limit_is_inlined_where_a_constant_argument_drops_its_long_branch_and_not_where_none_is_passed() {
        let limits = [CALLEE_LIMIT, 10];
        let units = inlined(parsed_units(&chosen_by("v1"), &limits));
        is((calls(&units[0].func), run(&units, "u0:0", 3)), (0, 6), "a caller passing the constant one")
            .expect("the long branch the constant rules out is not counted, so the call takes the body");
        let units = inlined(parsed_units(&chosen_by("v0"), &limits));
        is((calls(&units[0].func), run(&units, "u0:0", 3)), (1, 6), "a caller passing its own parameter")
            .expect("with nothing constant passed, the callee is over its limit and stays a call");
    }

    const NESTED: &str = "
function u0:60(i64) -> i64 {
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:61 sig0

block0(v0: i64):
    v1 = iconst.i64 1
    v2 = call fn0(v1, v0)
    return v2
}

function u0:61(i64, i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:62 sig0
    sig1 = (i64, i64)
    fn1 = colocated u0:63 sig1

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    call fn1(v2, v1)
    v3 = call fn0(v0, v1)
    v4 = load.i64 notrap v2
    v5 = iadd v3, v4
    return v5
}

function u0:62(i64, i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64, i64)
    fn0 = colocated u0:63 sig0

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    v3 = iconst.i64 100
    call fn0(v2, v3)
    v4 = iconst.i64 0
    v5 = icmp eq v0, v4
    brif v5, block1, block2

block1:
    v10 = iadd v1, v1
    v11 = imul v10, v1
    v12 = imul v11, v1
    v13 = imul v12, v1
    v14 = imul v13, v1
    v15 = imul v14, v1
    v16 = imul v15, v1
    v17 = imul v16, v1
    return v17

block2:
    v30 = load.i64 notrap v2
    v31 = iadd v30, v1
    return v31
}

function u0:63(i64, i64) {
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}

function u0:64(i64) -> i64 {
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:62 sig0

block0(v0: i64):
    v1 = iconst.i64 1
    v2 = call fn0(v1, v0)
    v3 = call fn0(v1, v2)
    return v3
}
";

    #[test]
    fn a_copy_inlined_inside_another_copy_keeps_a_place_apart_from_it_and_copies_at_the_callers_own_calls_share_one() {
        let units = inlined(parsed_units(NESTED, &[0, CALLEE_LIMIT, 10, 0, 0]));
        let caller = &units[0].func;
        is((calls(caller), slot_bytes(caller), run(&units, "u0:60", 3)), (2, 32, 106), "a callee's copy made inside its caller's copy")
            .expect("the outer copy's slot is live across the inner copy, so the inner copy's slot takes a place of its own");
        let caller = &units[4].func;
        is((calls(caller), slot_bytes(caller), run(&units, "u0:64", 3)), (2, 16, 203), "two copies at the caller's own calls")
            .expect("copies at two of the caller's own calls are never live at once and share one place");
    }

    fn kept_slot(second_escapes: &str) -> String {
        format!(
            "
function u0:70(i64) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = colocated u0:71 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}}

function u0:71(i64) -> i64 {{
    ss0 = explicit_slot 8
    ss1 = explicit_slot 8
    sig0 = (i64, i64)
    fn0 = colocated u0:73 sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    call fn0(v1, v0)
    v2 = stack_addr.i64 ss1
    store notrap v0, v2
    {second_escapes}
    v3 = load.i64 notrap v2
    v4 = load.i64 notrap v1
    v5 = iadd v3, v4
    return v5
}}

function u0:73(i64, i64) {{
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}}
"
        )
    }

    fn slots_and_run(second_escapes: &str) -> (usize, i64) {
        let units = inlined(parsed_units(&kept_slot(second_escapes), &[0, CALLEE_LIMIT, 0]));
        (units[0].func.sized_stack_slots.len(), run(&units, "u0:70", 3))
    }

    #[test]
    fn a_copy_brings_only_the_slots_its_callee_still_addresses_and_one_whose_address_escapes_comes_along() {
        is(slots_and_run(""), (1, 6), "the caller of a callee whose second slot was promoted away")
            .expect("the promoted slot is dropped from the kept body, so its copy brings only the slot that escapes");
        is(slots_and_run("call fn0(v2, v0)"), (2, 6), "the caller of a callee whose second slot escapes too")
            .expect("a slot whose address escapes stays addressed, so its copy brings it along");
    }

    fn shared_module(caller: u32, callee: u32, helper: u32, factor: i64) -> String {
        format!(
            "
function u0:{caller}(i64) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = colocated u0:{callee} sig0
    fn1 = colocated u0:{helper} sig0

block0(v0: i64):
    v1 = call fn0(v0)
    v2 = call fn1(v1)
    return v2
}}

function u0:{callee}(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 {factor}
    v2 = imul v0, v1
    return v2
}}

function u0:{helper}(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 1
    v2 = iadd v0, v1
    return v2
}}
"
        )
    }

    struct TableNames(Vec<(u32, &'static str)>);

    impl crate::Names for TableNames {
        fn portable(&self, namespace: u32, index: u32) -> Option<crate::Name> {
            let &(_, name) = self.0.iter().find(|&&(id, _)| namespace == 0 && id == index)?;
            Some(crate::Name::Function(name.to_string()))
        }

        fn local(&self, name: &crate::Name) -> Option<u32> {
            let crate::Name::Function(name) = name else { return None };
            self.0.iter().find(|&&(_, known)| known == name).map(|&(id, _)| id)
        }
    }

    fn optimized_through(cache: &crate::Cache, ids: [u32; 3], factor: i64) -> (usize, i64) {
        let names = TableNames(vec![(ids[0], "caller"), (ids[1], "callee"), (ids[2], "helper")]);
        let mut units = parsed_units(&shared_module(ids[0], ids[1], ids[2], factor), &[0, CALLEE_LIMIT, 0]);
        let isa = cranelift_native::builder().expect("a host ISA").finish(settings::Flags::new(settings::builder())).expect("the host ISA builds");
        let mut starts = 0;
        let shared = crate::Shared { cache, names: &names };
        inline_bottom_up(&mut units, &*isa, &mut HashMap::new(), Hold::WhileNeeded, &Default::default(), Some(shared), &mut |_, pass, _| starts += usize::from(pass == "start"));
        (starts, run(&units, &format!("u0:{}", ids[0]), 3))
    }

    fn names_left(helper_limit: usize) -> usize {
        let units = inlined(parsed_units(&shared_module(90, 91, 92, 5), &[0, CALLEE_LIMIT, helper_limit]));
        units[0].func.params.user_named_funcs().len()
    }

    #[test]
    fn a_function_names_only_the_callees_it_still_calls_once_their_bodies_are_inlined() {
        is(names_left(CALLEE_LIMIT), 0, "a caller whose two callees were both inlined").expect("neither call is left, so neither name is");
        is(names_left(0), 1, "a caller whose helper is never inlined").expect("the helper is still called, so its name stays");
    }

    #[test]
    fn a_module_meeting_functions_another_already_optimized_takes_them_from_the_cache_and_one_whose_callee_differs_does_not() {
        let cache = crate::Cache::default();
        is(optimized_through(&cache, [90, 91, 92], 5), (3, 16), "the first module through the cache")
            .expect("nothing is cached yet, so all three functions are optimized");
        is(optimized_through(&cache, [20, 21, 22], 5), (0, 16), "a second module with the same functions under other ids")
            .expect("every function's key matches, so all three come from the cache, renamed into the second module");
        let cache = crate::Cache::default();
        optimized_through(&cache, [90, 91, 92], 5);
        is(optimized_through(&cache, [20, 21, 22], 7), (2, 22), "a second module whose callee multiplies by 7")
            .expect("the callee differs, and the caller's key carries the callee's, so both are optimized again and only the helper is shared");
    }

    fn kept_block(entry_branch: &str) -> String {
        format!(
            "
function u0:80(i64) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = colocated u0:81 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}}

function u0:81(i64) -> i64 {{
block0(v0: i64):
    {entry_branch}

block1:
    v4 = iconst.i64 1
    v1 = iadd v0, v4
    return v1

block2:
    v2 = imul v0, v0
    v3 = imul v2, v0
    return v3
}}
"
        )
    }

    fn block_entities_and_run(entry_branch: &str) -> (u32, i64) {
        let mut inlined_blocks = None;
        let mut watch = |id: u32, pass: &str, func: &Function| {
            if id == 80 && pass == "inline" && inlined_blocks.is_none() {
                inlined_blocks = Some(func.dfg.num_blocks() as u32);
            }
        };
        let units = inlined_watching(parsed_units(&kept_block(entry_branch), &[0, CALLEE_LIMIT]), &mut HashMap::new(), Hold::WhileNeeded, &Default::default(), &mut watch);
        (inlined_blocks.expect("the caller is inlined"), run(&units, "u0:80", 3))
    }

    fn bodies_left(hold: Hold) -> Vec<u32> {
        let mut bodies = HashMap::new();
        inlined_watching(parsed_units(&kept_block("jump block1"), &[0, CALLEE_LIMIT]), &mut bodies, hold, &Default::default(), &mut |_, _, _| {});
        let mut left: Vec<u32> = bodies.into_keys().collect();
        left.sort_unstable();
        left
    }

    #[test]
    fn a_body_is_let_go_once_nothing_left_can_inline_it_unless_every_body_is_held() {
        is(bodies_left(Hold::WhileNeeded), Vec::new(), "bodies left once the caller has taken its callee's").expect("the callee's body goes with its last caller");
        is(is(bodies_left(Hold::Always), Vec::new(), "bodies left when every body is held"), Err("bodies left when every body is held: got [81], wanted []".to_string()), "holding every body")
            .expect("a body held for later runs stays");
    }

    #[test]
    fn a_copy_brings_only_the_blocks_its_callee_still_lays_out_and_one_still_reached_comes_along() {
        is(block_entities_and_run("jump block1"), (3, 4), "the caller of a callee whose second block is never reached")
            .expect("the unreached block is out of the callee's layout, so its copy makes no block for it");
        is(block_entities_and_run("brif v0, block1, block2"), (5, 4), "the caller of a callee that reaches both blocks")
            .expect("a reached block is in the callee's layout, so its copy makes a block for it");
    }

    const THROUGH_A_TABLE: &str = "
function u0:0(i64) -> i64 {
    gv0 = symbol colocated u1:5
    sig0 = (i64) -> i64

block0(v0: i64):
    v1 = symbol_value.i64 gv0
    v2 = load.i64 notrap v1+8
    v3 = call_indirect sig0, v2(v0)
    return v3
}

function u0:1(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 3
    v2 = imul v0, v1
    return v2
}
";

    fn indirect_calls(func: &Function) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::CallIndirect)
            .count()
    }

    fn table(writable: bool) -> crate::Constants {
        if writable {
            return crate::Constants::default();
        }
        let callee = crate::Symbol { namespace: 0, index: 1, colocated: true };
        let pointers = vec![crate::Pointer { offset: 8, target: Some((callee, 0)) }];
        crate::Constants::from_iter([(5, crate::Constant { bytes: vec![0; 16], pointers })])
    }

    #[test]
    fn a_function_called_through_read_only_data_is_inlined_and_one_called_through_writable_data_stays_indirect() {
        let units = inlined_reading(parsed_units(THROUGH_A_TABLE, &[CALLEE_LIMIT, CALLEE_LIMIT]), &mut HashMap::new(), &table(false));
        is((indirect_calls(&units[0].func), calls(&units[0].func), run(&units, "u0:0", 2)), (0, 0, 6), "a call through a vtable")
            .expect("the table's slot is the callee, so the call is direct and takes the callee's body");

        let units = inlined_reading(parsed_units(THROUGH_A_TABLE, &[CALLEE_LIMIT, CALLEE_LIMIT]), &mut HashMap::new(), &table(true));
        is((indirect_calls(&units[0].func), calls(&units[0].func)), (1, 0), "a call through writable data")
            .expect("nothing is known about writable data, so the call stays indirect");
    }

    const LOOP_PAST_A_COLD_EXIT: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 1
    jump block1(v0, v1)

block1(v2: i64, v3: i64):
    v13 = iconst.i64 0
    v4 = icmp ne v2, v13
    brif v4, block3, block2

block2 cold:
    v5 = iconst.i64 -1
    return v5

block3:
    v6 = iconst.i64 0x0123_4567_89ab_cdef
    v7 = imul v3, v6
    v8 = iconst.i64 1000
    v9 = imul v2, v8
    v15 = iadd v7, v9
    v14 = iconst.i64 -1
    v10 = iadd v2, v14
    v11 = icmp sgt v10, v13
    brif v11, block1(v10, v15), block4(v15)

block4(v12: i64):
    return v12
}
";

    fn block_of_constant(func: &Function, value: i64) -> Option<String> {
        let builds = |arg: cranelift_codegen::ir::Value| {
            let def = func.dfg.value_def(arg).inst()?;
            match func.dfg.insts[def] {
                InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } if imm.bits() == value => {
                    func.layout.inst_block(def)
                }
                _ => None,
            }
        };
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .find_map(|inst| func.dfg.inst_values(inst).find_map(builds))
            .map(|block| block.to_string())
    }

    #[test]
    fn a_wide_constant_in_a_loop_is_built_once_before_it_even_past_a_cold_exit() {
        let units = inlined(parsed_units(LOOP_PAST_A_COLD_EXIT, &[CALLEE_LIMIT]));
        let placed = block_of_constant(&units[0].func, 0x0123_4567_89ab_cdef);
        is(placed.as_deref(), Some("block0"), "the block that builds the wide constant")
            .expect("a constant needing several instructions leaves the loop for the block that dominates it");
    }

    const LOOP_THROUGH_A_COLD_BLOCK: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 1
    jump block1(v0, v1)

block1(v2: i64, v3: i64):
    v13 = iconst.i64 0
    v4 = icmp ne v2, v13
    brif v4, block3(v3), block2

block2 cold:
    v5 = iconst.i64 0x0fed_cba9_8765_4321
    v16 = imul v3, v5
    jump block3(v16)

block3(v17: i64):
    v6 = iconst.i64 0x0123_4567_89ab_cdef
    v7 = imul v17, v6
    v14 = iconst.i64 -1
    v10 = iadd v2, v14
    v11 = icmp sgt v10, v13
    brif v11, block1(v10, v7), block4(v7)

block4(v12: i64):
    return v12
}
";

    #[test]
    fn a_wide_constant_only_a_cold_block_in_a_loop_uses_stays_in_that_block() {
        let units = inlined(parsed_units(LOOP_THROUGH_A_COLD_BLOCK, &[CALLEE_LIMIT]));
        let placed = block_of_constant(&units[0].func, 0x0fed_cba9_8765_4321);
        is(placed.as_deref(), Some("block2"), "the block that builds the cold block's constant")
            .expect("a value only a cold block uses is built there and not hoisted into the loop's way in");
    }

    #[test]
    fn a_wide_constant_the_hot_body_of_the_same_loop_uses_is_built_before_it() {
        let units = inlined(parsed_units(LOOP_THROUGH_A_COLD_BLOCK, &[CALLEE_LIMIT]));
        let placed = block_of_constant(&units[0].func, 0x0123_4567_89ab_cdef);
        is(placed.as_deref(), Some("block0"), "the block that builds the hot body's constant")
            .expect("a constant the loop's hot body uses still leaves the loop");
    }

    #[test]
    fn a_narrow_constant_in_a_loop_is_built_where_it_is_used() {
        let units = inlined(parsed_units(LOOP_PAST_A_COLD_EXIT, &[CALLEE_LIMIT]));
        let placed = block_of_constant(&units[0].func, 1000);
        is(placed.as_deref(), Some("block3"), "the block that builds the narrow constant")
            .expect("a constant one instruction builds stays beside its use inside the loop");
    }

    fn in_two_batches(kept_between: bool) -> Vec<Unit> {
        let mut units = parsed_units(TWICE, &[CALLEE_LIMIT, CALLEE_LIMIT]);
        let mut bodies = HashMap::new();
        let callee = inlined_with(vec![units.pop().expect("the callee")], &mut bodies);
        if !kept_between {
            bodies.clear();
        }
        let caller = inlined_with(units, &mut bodies);
        caller.into_iter().chain(callee).collect()
    }

    #[test]
    fn a_body_finished_in_an_earlier_batch_is_inlined_in_a_later_one() {
        let units = in_two_batches(true);
        is((calls(&units[0].func), run(&units, "u0:0", 2)), (0, 18), "a caller compiled after its callee, with the callee's body kept")
            .expect("the callee's body, kept from the first batch, is inlined into both calls in the second");

        let units = in_two_batches(false);
        is((calls(&units[0].func), run(&units, "u0:0", 2)), (2, 18), "the same two batches with nothing kept between them")
            .expect("with no body kept from the first batch, both calls stay calls");
    }

    const SLOTTED: &str = "
function u0:6(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = colocated u0:7 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}

function u0:7(i64) -> i64 {
    ss0 = explicit_slot 8

block0(v0: i64):
    nop
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    jump block1

block1:
    v2 = stack_addr.i64 ss0
    v3 = load.i64 notrap v2
    v4 = iadd v3, v3
    return v4
}
";

    #[test]
    fn a_callee_is_measured_after_its_slots_become_values() {
        let units = inlined(parsed_units(SLOTTED, &[CALLEE_LIMIT, 2]));
        is((calls(&units[0].func), run(&units, "u0:6", 5)), (0, 10), "a caller of a callee that is two instructions once promoted")
            .expect("the callee's add and return fit a limit of two, its nop and its jump costing nothing, so the caller takes its body");

        let units = inlined(parsed_units(SLOTTED, &[CALLEE_LIMIT, 1]));
        is((calls(&units[0].func), run(&units, "u0:6", 5)), (1, 10), "a caller of the same callee under a limit of one")
            .expect("two instructions do not fit a limit of one, so the callee stays a call");
    }

    const STATIC: &str = "
function u0:4() -> i64 {
    sig0 = () -> i64
    fn0 = colocated u0:5 sig0

block0:
    v0 = call fn0()
    return v0
}

function u0:5() -> i64 {
    gv0 = symbol colocated u1:7

block0:
    v0 = symbol_value.i64 gv0
    v1 = load.i64 notrap v0
    return v1
}
";

    fn symbols(func: &Function) -> Vec<(u32, u32)> {
        func.global_values
            .values()
            .filter_map(|data| match data {
                GlobalValueData::Symbol { name: ExternalName::User(name), .. } => {
                    let name = &func.params.user_named_funcs()[*name];
                    Some((name.namespace, name.index))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_inlined_static_keeps_its_own_name() {
        let units = inlined(parsed_units(STATIC, &[CALLEE_LIMIT, CALLEE_LIMIT]));
        is((calls(&units[0].func), symbols(&units[0].func)), (0, vec![(1, 7)]), "a caller of a callee that reads a static")
            .expect("the caller takes the callee's body and its symbol still names the static, not the caller's own callee");

        let units = inlined(parsed_units(STATIC, &[CALLEE_LIMIT, 0]));
        is((calls(&units[0].func), symbols(&units[0].func)), (1, vec![]), "a caller of a callee with no room to inline")
            .expect("a callee that stays a call leaves the caller with no symbol of its own");
    }

    const RECURSION: &str = "
function u0:2(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = colocated u0:2 sig0

block0(v0: i64):
    brif v0, block1, block2

block1:
    v1 = iconst.i64 1
    v2 = isub v0, v1
    v3 = call fn0(v2)
    v4 = iadd v3, v0
    return v4

block2:
    return v0
}

function u0:3(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = colocated u0:2 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}
";

    #[test]
    fn a_function_never_takes_its_own_body() {
        let alone = inlined(parsed_units(RECURSION, &[0, 0]));
        let units = inlined(parsed_units(RECURSION, &[CALLEE_LIMIT, CALLEE_LIMIT]));
        is(
            (super::size(&units[0].func), calls(&units[0].func), run(&units, "u0:2", 4)),
            (super::size(&alone[0].func), 1, 10),
            "a function that calls itself",
        )
        .expect("the recursive function comes out as it does when nothing may be inlined, its call to itself a call, and the sum is unchanged");
        is(
            (units[1].func.layout.blocks().count(), calls(&units[1].func), run(&units, "u0:3", 4)),
            (4, 1, 10),
            "the recursive function's caller",
        )
        .expect("the caller takes the recursive function's three blocks, whose own call to itself comes with them");
    }

    const INDEXED: &str = "
function u0:20(i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:21 sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 3
    store notrap v2, v1
    store notrap v0, v1+8
    v3 = iconst.i64 1
    v4 = call fn0(v1, v3)
    return v4
}

function u0:21(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2 = iconst.i64 8
    v3 = imul v1, v2
    v4 = iadd v0, v3
    v5 = load.i64 notrap v4
    return v5
}

function u0:22(i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64, i64) -> i64
    fn0 = colocated u0:21 sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 3
    store notrap v2, v1
    v3 = iconst.i64 9
    store notrap v3, v1+8
    v4 = call fn0(v1, v0)
    return v4
}
";

    fn memory_ops(func: &Function) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| matches!(func.dfg.insts[inst].opcode(), Opcode::Load | Opcode::Store | Opcode::StackAddr))
            .count()
    }

    fn slot_bytes(func: &Function) -> u32 {
        func.sized_stack_slots.values().map(|slot| slot.size).sum()
    }

    #[test]
    fn an_offset_the_mid_end_makes_constant_still_frees_the_slot() {
        let units = inlined(parsed_units(INDEXED, &[CALLEE_LIMIT, CALLEE_LIMIT, CALLEE_LIMIT]));
        let caller = &units[0].func;
        is((calls(caller), memory_ops(caller), slot_bytes(caller), run(&units, "u0:20", 9)), (0, 0, 0, 9), "a caller reading its own slot through a callee at a constant index")
            .expect("once the mid-end folds the index times eight into a constant, the slot is promoted and leaves no load, store or frame space");

        let caller = &units[2].func;
        is((calls(caller), memory_ops(caller), slot_bytes(caller), run(&units, "u0:22", 1)), (0, 4, 16, 9), "the same read at an index the caller is given")
            .expect("an index known only at run time keeps the slot in memory, with its two stores, its address and the load");
    }

    const COPIES: &str = "
function u0:30(i64, i64) {
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}

function u0:31(i64) -> i64 {
    ss0 = explicit_slot 16
    ss1 = explicit_slot 16
    sig0 = (i64, i64)
    fn0 = u0:30 sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    call fn0(v1, v0)
    v2 = stack_addr.i64 ss1
    v3 = iconst.i64 1
    v4 = iadd v0, v3
    call fn0(v2, v4)
    v5 = load.i64 notrap v1
    v6 = load.i64 notrap v2
    v7 = iadd v5, v6
    return v7
}

function u0:32(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = u0:31 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    v2 = call fn0(v1)
    return v2
}

function u0:33(i64) -> i64 {
    ss0 = explicit_slot 16
    sig0 = (i64) -> i64
    fn0 = u0:31 sig0
    sig1 = (i64, i64)
    fn1 = u0:30 sig1

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    call fn1(v1, v0)
    v2 = call fn0(v0)
    v3 = call fn0(v2)
    v4 = load.i64 notrap v1
    v5 = iadd v3, v4
    return v5
}
";

    #[test]
    fn copies_of_one_callee_inlined_at_two_calls_share_their_places() {
        let mut units = parsed_units(COPIES, &[0, CALLEE_LIMIT, 0, 0]);
        units[3].overlaps = crate::Overlaps::new(&[StackSlot::from_u32(0)], |a, b| a == b);
        let units = inlined(units);
        let caller = &units[2].func;
        is((calls(caller), slot_bytes(caller), run(&units, "u0:32", 3)), (4, 32, 15), "a callee holding two slots at once, inlined twice")
            .expect("the second copy's two slots take the first copy's two places, which stay apart from each other, and the result is unchanged");

        let caller = &units[3].func;
        is((calls(caller), slot_bytes(caller), run(&units, "u0:33", 3)), (5, 48, 18), "the same two copies in a caller holding a slot of its own across both")
            .expect("the caller's own slot is live through both copies and keeps its own place beside their two");
    }

    const PHASES: &str = "
function u0:40(i64, i64) {
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}

function u0:41(i64) -> i64 {
    ss0 = explicit_slot 16
    ss1 = explicit_slot 16
    ss2 = explicit_slot 16
    sig0 = (i64, i64)
    fn0 = u0:40 sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    call fn0(v1, v0)
    v2 = load.i64 notrap v1
    v3 = stack_addr.i64 ss1
    call fn0(v3, v2)
    v4 = stack_addr.i64 ss2
    v5 = iconst.i64 10
    v6 = iadd v0, v5
    call fn0(v4, v6)
    v7 = load.i64 notrap v3
    v8 = load.i64 notrap v4
    v9 = iadd v7, v8
    return v9
}

function u0:42(i64) -> i64 {
    sig0 = (i64) -> i64
    fn0 = u0:41 sig0

block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}
";

    #[test]
    fn a_place_holding_two_slots_stays_apart_from_what_either_overlaps_once_inlined() {
        let mut units = parsed_units(PHASES, &[0, CALLEE_LIMIT, 0]);
        let slots: Vec<StackSlot> = (0..3).map(StackSlot::from_u32).collect();
        units[1].overlaps = crate::Overlaps::new(&slots, |a, b| a == b || (a > 0 && b > 0));
        let units = inlined(units);

        let callee = &units[1].func;
        is((slot_bytes(callee), run(&units, "u0:41", 3)), (32, 16), "a slot read early and two slots live together late")
            .expect("the early slot gives its place to one of the late two, and the other late slot keeps its own");

        let caller = &units[2].func;
        is((calls(caller), slot_bytes(caller), run(&units, "u0:42", 3)), (3, 32, 16), "the same callee inlined")
            .expect("the place holding the early slot and a late one is live beside the other late slot, so the copy keeps both places and the sum");
    }
}

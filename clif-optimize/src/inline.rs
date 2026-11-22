use std::borrow::Cow;
use std::collections::HashMap;

use cranelift_codegen::Context;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::inline::{Inline, InlineCommand};
use cranelift_codegen::ir::{Endianness, ExternalName, FuncRef, Function, Inst, InstructionData, Opcode, Value};
use cranelift_codegen::isa::TargetIsa;

use super::promote::promote_stack_slots;
use super::share::{Inlined, Overlaps, share_stack_slots};
use super::decided::decide;
use super::edges::{pass_known_constants, settle_constant_params, share_splits};
use super::folded::fold_constants;
use super::forward::forward_slot_values;
use super::ranges::prove_ranges;
use super::thread::thread;

pub const CALLEE_LIMIT: usize = 240;
pub const ALWAYS_LIMIT: usize = 960;
const CALLER_LIMIT: usize = 12000;

pub struct Unit {
    pub id: u32,
    pub func: Function,
    pub limit: usize,
    pub overlaps: Overlaps,
}

const RANGE_ROUNDS: usize = 3;

pub struct Body {
    func: Function,
    overlaps: Overlaps,
}

pub type Watch<'w> = dyn FnMut(u32, &str, &Function) + 'w;

type Fold = (&'static str, fn(&mut Function) -> usize);

const FOLDS: [Fold; 4] = [
    ("fold constants", fold_constants),
    ("pass known constants", pass_known_constants),
    ("settle constant params", settle_constant_params),
    ("share splits", share_splits),
];

pub fn inline_bottom_up(units: &mut [Unit], isa: &dyn TargetIsa, bodies: &mut HashMap<u32, Body>, watch: &mut Watch<'_>) {
    assert_eq!(
        isa.endianness(),
        Endianness::Little,
        "stack slot promotion joins and splits bytes in little-endian order"
    );
    let index: HashMap<u32, usize> = units.iter().enumerate().map(|(at, unit)| (unit.id, at)).collect();
    let calls: Vec<Vec<usize>> = units.iter().map(|unit| callees(&unit.func, &index)).collect();
    for at in post_order(&calls) {
        let id = units[at].id;
        let func = std::mem::replace(&mut units[at].func, Function::new());
        watch(id, "start", &func);
        let budget = CALLER_LIMIT.saturating_sub(size(&func));
        let mut context = Context::for_function(func);
        let mut inliner = Inliner { bodies, budget, copies: Vec::new() };
        context.inline(&mut inliner).expect("a function of the unit takes its callees' bodies");
        watch(id, "inline", &context.func);
        if thread(&mut context.func) > 0 {
            context.compute_cfg();
            context.compute_domtree();
            context.eliminate_unreachable_code(isa).expect("a threaded function drops the blocks it no longer reaches");
        }
        watch(id, "thread", &context.func);
        let copies: Vec<Inlined<'_>> = inliner
            .copies
            .iter()
            .map(|&(first, callee)| {
                let body = &bodies[&callee];
                Inlined { first, slots: body.func.sized_stack_slots.len() as u32, overlaps: &body.overlaps }
            })
            .collect();
        let mut overlaps = units[at].overlaps.with_inlined(&copies);
        promote_stack_slots(&mut context.func);
        watch(id, "promote stack slots", &context.func);
        context.optimize(isa, &mut ControlPlane::default()).expect("a function of the unit optimizes");
        watch(id, "optimize", &context.func);
        if promote_stack_slots(&mut context.func) > 0 {
            watch(id, "promote stack slots", &context.func);
            context.optimize(isa, &mut ControlPlane::default()).expect("a function of the unit optimizes");
            watch(id, "optimize", &context.func);
        }
        loop {
            let mut changed = 0;
            for (pass, run) in FOLDS {
                changed += run(&mut context.func);
                watch(id, pass, &context.func);
            }
            if changed == 0 {
                break;
            }
            context.optimize(isa, &mut ControlPlane::default()).expect("a folded function optimizes");
            watch(id, "optimize", &context.func);
        }
        if forward_slot_values(&mut context.func) > 0 {
            watch(id, "forward slot values", &context.func);
            context.optimize(isa, &mut ControlPlane::default()).expect("a function with forwarded slot values optimizes");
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
            context.optimize(isa, &mut ControlPlane::default()).expect("a function with proved ranges optimizes");
            watch(id, "optimize", &context.func);
        }
        if decide(&mut context.func) > 0 {
            context.compute_cfg();
            context.compute_domtree();
            context.eliminate_unreachable_code(isa).expect("a decided function drops the blocks it no longer reaches");
        }
        watch(id, "decide", &context.func);
        share_stack_slots(&mut context.func, &mut overlaps);
        watch(id, "share stack slots", &context.func);
        let func = context.func;
        if size(&func) <= units[at].limit {
            bodies.insert(units[at].id, Body { func: func.clone(), overlaps });
        }
        units[at].func = func;
    }
}

struct Inliner<'a> {
    bodies: &'a HashMap<u32, Body>,
    budget: usize,
    copies: Vec<(u32, u32)>,
}

impl Inline for Inliner<'_> {
    fn inline(
        &mut self,
        caller: &Function,
        _call: Inst,
        _opcode: Opcode,
        callee: FuncRef,
        _args: &[Value],
    ) -> InlineCommand<'_> {
        let Some((id, body)) = user_id(caller, callee).and_then(|id| Some((id, self.bodies.get(&id)?)))
        else {
            return InlineCommand::KeepCall;
        };
        let cost = size(&body.func);
        if cost > self.budget {
            return InlineCommand::KeepCall;
        }
        self.budget -= cost;
        self.copies.push((caller.sized_stack_slots.len() as u32, id));
        InlineCommand::Inline { callee: Cow::Borrowed(&body.func), visit_callee: false }
    }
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

fn callees(func: &Function, index: &HashMap<u32, usize>) -> Vec<usize> {
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| match func.dfg.insts[inst] {
            InstructionData::Call { func_ref, .. } => callee_index(func, func_ref, index),
            _ => None,
        })
        .collect()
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

fn size(func: &Function) -> usize {
    func.layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| !matches!(func.dfg.insts[inst].opcode(), Opcode::Nop | Opcode::Jump))
        .count()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{ExternalName, Function, GlobalValueData, InstructionData, Opcode, StackSlot, UserFuncName};
    use cranelift_codegen::settings::{self, Configurable};
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::{Body, CALLEE_LIMIT, Unit, inline_bottom_up};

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
                Unit { id: name.index, func, limit, overlaps: crate::Overlaps::default() }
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
        inlined_with(units, &mut HashMap::new())
    }

    fn inlined_with(mut units: Vec<Unit>, bodies: &mut HashMap<u32, Body>) -> Vec<Unit> {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("opt_level is a Cranelift setting");
        let flags = settings::Flags::new(flags);
        let isa = cranelift_native::builder().expect("a host ISA").finish(flags.clone()).expect("the host ISA builds");
        inline_bottom_up(&mut units, &*isa, bodies, &mut |_, _, _| {});
        for unit in &units {
            cranelift_codegen::verify_function(&unit.func, &flags).expect("every function passes the verifier after inlining");
        }
        units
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
            (5, 1, 10),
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

fn host_isa() -> Result<cranelift_codegen::isa::OwnedTargetIsa, String> {
    use cranelift_codegen::settings::{self, Configurable};
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    cranelift_codegen::isa::lookup_by_name(std::env::consts::ARCH).map_err(|e| e.to_string())?.finish(settings::Flags::new(flags)).map_err(|e| e.to_string())
}

fn after_inlining(text: &str) -> Result<Function, String> {
    let func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let mut units = vec![Unit { id: 0, func, limit: 0, overlaps: Overlaps::default() }];
    inline_bottom_up(&mut units, &*host_isa()?, &mut HashMap::new(), &mut |_, _, _| {});
    Ok(units.remove(0).func)
}

fn counted(func: &Function, opcode: Opcode) -> usize {
    func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == opcode).count()
}

fn read_twice_in_a_loop(between: &str) -> String {
    format!(
        "function u0:0(i64, i64, i64) -> i64 {{\nblock0(v0: i64, v1: i64, v30: i64):\n    v2 = iconst.i64 0\n    jump block1(v2)\nblock1(v3: i64):\n    v4 = iconst.i64 3\n    v5 = ishl v3, v4\n    v6 = iadd v0, v5\n    v7 = load.i64 notrap aligned v6\n    v8 = iconst.i64 0\n    v9 = icmp slt v7, v8\n    brif v9, block3, block2\nblock3 cold:\n    return v8\nblock2:\n{between}    v10 = load.i64 notrap aligned v6\n    v11 = iadd v10, v7\n    store notrap aligned v11, v6\n    v12 = iconst.i64 1\n    v13 = iadd v3, v12\n    v14 = icmp slt v13, v1\n    brif v14, block1(v13), block4\nblock4:\n    return v13\n}}\n"
    )
}

fn read_once(between: &str, what: &str) -> Result<(), String> {
    let loads = after_inlining(&read_twice_in_a_loop(between)).map(|func| counted(&func, Opcode::Load));
    match loads == Ok(1) {
        true => Ok(()),
        false => Err(format!("{what}: got {loads:?} loads, wanted Ok(1)")),
    }
}

#[sapling::seed(inline_bottom_up)]
fn an_element_read_again_past_a_guard_in_a_loop_that_stores_is_loaded_once() -> Result<(), String> {
    read_once("", "the same element read again just past the guard")
}

#[sapling::breaks(an_element_read_again_past_a_guard_in_a_loop_that_stores_is_loaded_once)]
fn an_element_read_again_past_a_store_somewhere_unknown_is_loaded_twice() -> Result<(), String> {
    read_once("    store notrap aligned v1, v30\n", "the same element read again after a store through another address")
}

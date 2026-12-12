use rustc_hash::FxHashMap as HashMap;

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::{CondCode, IntCC};
use cranelift_codegen::ir::{Block, BlockArg, Function, Inst, InstBuilder, InstructionData, Opcode, Type, Value, ValueDef};
use cranelift_codegen::loop_analysis::{Loop, LoopAnalysis};

use crate::peel::innermost;

const COPIES: usize = 4;
const LARGEST_BODY: usize = 24;
const LARGEST_STEP: i64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Counter(i64),
    Sum,
    Fixed,
}

struct SumLoop {
    header: Block,
    entering: Inst,
    side: usize,
    roles: Vec<Role>,
    back: Vec<Value>,
    counter: usize,
    bound: Value,
    body: Vec<Inst>,
}

pub(crate) fn split_sums(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(func, &cfg, &domtree);
    let found: Vec<SumLoop> = innermost(&loops).into_iter().filter_map(|lp| sum_loop(func, &cfg, &loops, lp)).collect();
    for sums in &found {
        split(func, sums);
    }
    found.len()
}

fn constant(func: &Function, value: Value) -> Option<i64> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(value) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn computes_only(func: &Function, inst: Inst) -> bool {
    let data = &func.dfg.insts[inst];
    let opcode = data.opcode();
    if opcode == Opcode::Load {
        return data.memflags().is_some_and(|flags| func.dfg.mem_flags[flags].trap_code().is_none());
    }
    !(opcode.can_load()
        || opcode.can_store()
        || opcode.can_trap()
        || opcode.is_call()
        || opcode.is_branch()
        || opcode.is_terminator()
        || opcode.other_side_effects())
}

fn added_to(func: &Function, value: Value, param: Value) -> Option<Value> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(value) else { return None };
    let InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } = func.dfg.insts[inst] else { return None };
    match (a == param, b == param) {
        (true, false) => Some(b),
        (false, true) => Some(a),
        _ => None,
    }
}

fn uses_in(func: &Function, insts: &[Inst], value: Value) -> usize {
    insts.iter().map(|&inst| func.dfg.inst_args(inst).iter().filter(|&&arg| arg == value).count()).sum()
}

fn values(args: impl Iterator<Item = BlockArg>) -> Option<Vec<Value>> {
    args.map(|arg| match arg {
        BlockArg::Value(value) => Some(value),
        _ => None,
    })
    .collect()
}

fn same_operand(func: &Function, a: Value, b: Value) -> bool {
    let (a, b) = (func.dfg.resolve_aliases(a), func.dfg.resolve_aliases(b));
    a == b || matches!((constant(func, a), constant(func, b)), (Some(x), Some(y)) if x == y && func.dfg.value_type(a) == func.dfg.value_type(b))
}

fn same_value(func: &Function, a: Value, b: Value) -> bool {
    let (a, b) = (func.dfg.resolve_aliases(a), func.dfg.resolve_aliases(b));
    if a == b {
        return true;
    }
    let (Some(first), Some(second)) = (func.dfg.value_def(a).inst(), func.dfg.value_def(b).inst()) else { return false };
    match (func.dfg.insts[first], func.dfg.insts[second]) {
        (InstructionData::Binary { opcode: Opcode::Iadd, args: [x, y] }, InstructionData::Binary { opcode: Opcode::Iadd, args: [z, w] }) => {
            same_operand(func, x, z) && same_operand(func, y, w)
        }
        _ => false,
    }
}

fn counted(func: &Function, test: Value, leaves_when: bool, back: &[Value], roles: &[Role]) -> Option<(usize, Value)> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(test) else { return None };
    let InstructionData::IntCompare { opcode: Opcode::Icmp, cond, args: [a, b] } = func.dfg.insts[inst] else { return None };
    let counter = |value: Value| (0..back.len()).find(|&at| matches!(roles[at], Role::Counter(_)) && same_value(func, back[at], value));
    let (at, bound, cond) = match (counter(a), counter(b)) {
        (Some(at), None) => (at, b, cond),
        (None, Some(at)) => (at, a, cond.swap_args()),
        _ => return None,
    };
    let fits = matches!(
        (cond, leaves_when),
        (IntCC::Equal, true) | (IntCC::NotEqual, false) | (IntCC::UnsignedLessThan, false)
    );
    fits.then_some((at, bound))
}

fn sum_loop(func: &Function, cfg: &ControlFlowGraph, loops: &LoopAnalysis, lp: Loop) -> Option<SumLoop> {
    let header = loops.loop_header(lp);
    let members: Vec<Block> = func.layout.blocks().filter(|&block| loops.is_in_loop(block, lp)).collect();
    if members.len() > 2 {
        return None;
    }
    let pool = &func.dfg.value_lists;
    let last = func.layout.last_inst(header)?;
    let InstructionData::Brif { arg: test, blocks, .. } = func.dfg.insts[last] else { return None };
    let leaving = blocks.iter().position(|call| !loops.is_in_loop(call.block(pool), lp))?;
    let staying = blocks[1 - leaving];
    let (latch, back_call) = if staying.block(pool) == header {
        (None, staying)
    } else {
        let latch = staying.block(pool);
        if !func.dfg.block_params(latch).is_empty() || staying.args(pool).len() != 0 {
            return None;
        }
        let jump = func.layout.last_inst(latch)?;
        let InstructionData::Jump { destination, .. } = func.dfg.insts[jump] else { return None };
        if destination.block(pool) != header || cfg.pred_iter(latch).count() != 1 {
            return None;
        }
        (Some(latch), destination)
    };
    if members.len() != 1 + usize::from(latch.is_some()) {
        return None;
    }
    let mut entering = cfg.pred_iter(header).filter(|pred| !loops.is_in_loop(pred.block, lp));
    let into = entering.next()?;
    if entering.next().is_some() {
        return None;
    }
    let side = match func.dfg.insts[into.inst] {
        InstructionData::Jump { .. } => 0,
        InstructionData::Brif { blocks: [taken, otherwise], .. } if taken.block(pool) != otherwise.block(pool) => {
            usize::from(taken.block(pool) != header)
        }
        _ => return None,
    };
    let mut body: Vec<Inst> = func.layout.block_insts(header).filter(|&inst| inst != last).collect();
    if let Some(latch) = latch {
        let jump = func.layout.last_inst(latch)?;
        body.extend(func.layout.block_insts(latch).filter(|&inst| inst != jump));
    }
    if body.len() > LARGEST_BODY || !body.iter().all(|&inst| computes_only(func, inst)) {
        return None;
    }
    let back = values(back_call.args(pool))?;
    let params = func.dfg.block_params(header);
    let mut roles = Vec::with_capacity(params.len());
    for (&param, &passed) in params.iter().zip(&back) {
        let role = if passed == param {
            Role::Fixed
        } else if let Some(step) = added_to(func, passed, param).and_then(|added| constant(func, added))
            && (1..=LARGEST_STEP).contains(&step)
        {
            Role::Counter(step)
        } else {
            added_to(func, passed, param)?;
            let integer = func.dfg.value_type(param).is_int();
            let alone = uses_in(func, &body, param) == 1 && uses_in(func, &body, passed) == 0;
            if !integer || !alone {
                return None;
            }
            Role::Sum
        };
        roles.push(role);
    }
    if !roles.contains(&Role::Sum) {
        return None;
    }
    let (counter, bound) = counted(func, test, leaving == 0, &back, &roles)?;
    let bound_inside = match func.dfg.value_def(bound) {
        ValueDef::Result(inst, _) => func.layout.inst_block(inst).is_some_and(|block| loops.is_in_loop(block, lp)),
        ValueDef::Param(block, at) => block == header && roles[at] != Role::Fixed,
        _ => true,
    };
    if bound_inside {
        return None;
    }
    Some(SumLoop { header, entering: into.inst, side, roles, back, counter, bound, body })
}

fn step(sums: &SumLoop) -> i64 {
    let Role::Counter(step) = sums.roles[sums.counter] else { unreachable!("the counter's role is a counter") };
    step
}

fn far_from_bound(cursor: &mut FuncCursor<'_>, counter: Value, bound: Value, steps: i64) -> Value {
    let left = cursor.ins().isub(bound, counter);
    cursor.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, left, steps)
}

fn split(func: &mut Function, sums: &SumLoop) {
    let params: Vec<Value> = func.dfg.block_params(sums.header).to_vec();
    let types: Vec<Type> = params.iter().map(|&param| func.dfg.value_type(param)).collect();
    let guard = func.dfg.make_block();
    let unrolled = func.dfg.make_block();
    let gathered = func.dfg.make_block();
    for block in [guard, gathered, unrolled] {
        func.layout.insert_block(block, sums.header);
    }
    let guarded: Vec<Value> = types.iter().map(|&ty| func.dfg.append_block_param(guard, ty)).collect();
    let rolling: Vec<Value> = types.iter().map(|&ty| func.dfg.append_block_param(unrolled, ty)).collect();
    let sum_at: Vec<usize> = (0..params.len()).filter(|&at| sums.roles[at] == Role::Sum).collect();
    let extra: Vec<Vec<Value>> =
        sum_at.iter().map(|&at| (1..COPIES).map(|_| func.dfg.append_block_param(unrolled, types[at])).collect()).collect();
    let in_guard = |value: Value| params.iter().position(|&param| param == value).map_or(value, |at| guarded[at]);
    let in_unrolled = |value: Value, rolling: &[Value]| params.iter().position(|&param| param == value).map_or(value, |at| rolling[at]);
    let stride = step(sums) * COPIES as i64;

    let dfg = &mut func.dfg;
    let call = match &mut dfg.insts[sums.entering] {
        InstructionData::Jump { destination, .. } => destination,
        InstructionData::Brif { blocks, .. } => &mut blocks[sums.side],
        _ => unreachable!("a loop is entered by a jump or a brif"),
    };
    call.set_block(guard, &mut dfg.value_lists);

    let mut cursor = FuncCursor::new(func).at_bottom(guard);
    let counter = guarded[sums.counter];
    let bound = in_guard(sums.bound);
    let far = far_from_bound(&mut cursor, counter, bound, stride);
    let ahead = cursor.ins().icmp(IntCC::UnsignedLessThan, counter, bound);
    let go = cursor.ins().band(far, ahead);
    let mut into_unrolled: Vec<BlockArg> = guarded.iter().map(|&value| BlockArg::Value(value)).collect();
    for &at in &sum_at {
        for _ in 1..COPIES {
            let zero = cursor.ins().iconst(types[at], 0);
            into_unrolled.push(BlockArg::Value(zero));
        }
    }
    let into_header: Vec<BlockArg> = guarded.iter().map(|&value| BlockArg::Value(value)).collect();
    cursor.ins().brif(go, unrolled, &into_unrolled, sums.header, &into_header);

    let mut cursor = FuncCursor::new(cursor.func).at_bottom(unrolled);
    let mut stepped: Vec<Vec<Value>> = vec![Vec::with_capacity(COPIES); sum_at.len()];
    for copy in 0..COPIES {
        let mut map: HashMap<Value, Value> = HashMap::default();
        for (at, &param) in params.iter().enumerate() {
            let value = match sums.roles[at] {
                Role::Counter(step) if copy > 0 => cursor.ins().iadd_imm_u(rolling[at], step * copy as i64),
                Role::Sum if copy > 0 => extra[sum_at.iter().position(|&sum| sum == at).expect("a sum has its accumulators")][copy - 1],
                _ => rolling[at],
            };
            map.insert(param, value);
        }
        for &inst in &sums.body {
            let copied = cursor.func.dfg.clone_inst(inst);
            cursor.func.dfg.map_inst_values(copied, |value| map.get(&value).copied().unwrap_or(value));
            cursor.insert_inst(copied);
            for (&old, &new) in cursor.func.dfg.inst_results(inst).iter().zip(cursor.func.dfg.inst_results(copied)) {
                map.insert(old, new);
            }
        }
        for (slot, &at) in sum_at.iter().enumerate() {
            stepped[slot].push(map[&sums.back[at]]);
        }
    }
    let next: Vec<Value> = (0..rolling.len())
        .map(|at| match sums.roles[at] {
            Role::Counter(step) => cursor.ins().iadd_imm_u(rolling[at], step * COPIES as i64),
            _ => rolling[at],
        })
        .collect();
    let bound = in_unrolled(sums.bound, &rolling);
    let far = far_from_bound(&mut cursor, next[sums.counter], bound, stride);
    let mut again: Vec<BlockArg> = Vec::with_capacity(rolling.len() + sum_at.len() * (COPIES - 1));
    for at in 0..rolling.len() {
        let passed = match sums.roles[at] {
            Role::Sum => stepped[sum_at.iter().position(|&sum| sum == at).expect("a sum has its accumulators")][0],
            _ => next[at],
        };
        again.push(BlockArg::Value(passed));
    }
    for slot in &stepped {
        again.extend(slot[1..].iter().map(|&value| BlockArg::Value(value)));
    }
    cursor.ins().brif(far, unrolled, &again, gathered, &[]);

    let mut cursor = FuncCursor::new(cursor.func).at_bottom(gathered);
    let mut onward: Vec<BlockArg> = Vec::with_capacity(rolling.len());
    for at in 0..rolling.len() {
        let passed = match sums.roles[at] {
            Role::Sum => {
                let slot = &stepped[sum_at.iter().position(|&sum| sum == at).expect("a sum has its accumulators")];
                slot[1..].iter().fold(slot[0], |total, &part| cursor.ins().iadd(total, part))
            }
            _ => next[at],
        };
        onward.push(BlockArg::Value(passed));
    }
    cursor.ins().jump(sums.header, &onward);
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::split_sums;

    const CALLER: &str = "
function u0:1(i64) -> i64 {
    ss0 = explicit_slot 88
    fn0 = u0:0 (i64, i64) -> i64

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    v2 = iconst.i64 1
    store v2, v1
    v3 = iconst.i64 2
    store v3, v1+8
    v4 = iconst.i64 3
    store v4, v1+16
    v5 = iconst.i64 4
    store v5, v1+24
    v6 = iconst.i64 5
    store v6, v1+32
    v7 = iconst.i64 6
    store v7, v1+40
    v8 = iconst.i64 7
    store v8, v1+48
    v9 = iconst.i64 8
    store v9, v1+56
    v10 = iconst.i64 9
    store v10, v1+64
    v11 = iconst.i64 10
    store v11, v1+72
    v12 = iconst.i64 11
    store v12, v1+80
    v13 = call fn0(v1, v0)
    return v13
}
";

    fn summed(term: &str) -> Function {
        summed_stepping(term, "jump block1(v14, v12)")
    }

    fn summed_stepping(term: &str, back: &str) -> Function {
        let text = format!(
            "
function u0:0(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp eq v1, v2
    brif v3, block4(v2), block1(v2, v2)

block1(v4: i64, v5: i64):
    v6 = iconst.i64 3
    v7 = ishl v5, v6
    v8 = iadd v0, v7
    v9 = load.i64 notrap v8
    {term}
    v11 = iconst.i64 1
    v12 = iadd v5, v11
    v13 = icmp eq v12, v1
    brif v13, block3, block2

block2:
    v14 = iadd v4, v10
    {back}

block3:
    v15 = iadd v4, v10
    jump block4(v15)

block4(v16: i64):
    return v16
}}
"
        );
        cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0)
    }

    fn answers(callee: &Function) -> Vec<i64> {
        let caller = cranelift_reader::parse_functions(CALLER).expect("the caller's CLIF parses").remove(0);
        [0, 3, 5, 11]
            .into_iter()
            .map(|count| {
                let mut store = FunctionStore::default();
                store.add(caller.name.to_string(), &caller);
                store.add(callee.name.to_string(), callee);
                let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
                match interpreter.call_by_name("u0:1", &[DataValue::I64(count)]).expect("the caller runs in the interpreter") {
                    ControlFlow::Return(results) => match results[0] {
                        DataValue::I64(value) => value,
                        ref other => panic!("an i64 result, got {other:?}"),
                    },
                    _ => panic!("the caller returns"),
                }
            })
            .collect()
    }

    fn split(term: &str) -> (usize, Vec<i64>) {
        split_function(summed(term))
    }

    fn split_function(mut func: Function) -> (usize, Vec<i64>) {
        let before = answers(&func);
        let count = split_sums(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its sums split passes the verifier");
        assert_eq!(answers(&func), before, "splitting a sum keeps its answers");
        (count, before)
    }

    #[test]
    fn a_sum_of_values_read_in_turn_is_split_four_ways_and_one_whose_terms_read_the_running_sum_is_not() {
        assert_eq!(split("v10 = imul v9, v9"), (1, vec![0, 14, 55, 506]), "each term is its own element's square");
        assert_eq!(
            split("v17 = iconst.i64 1\n    v18 = band v4, v17\n    v19 = imul v9, v9\n    v10 = iadd v19, v18"),
            (0, vec![0, 15, 57, 511]),
            "each term adds the running sum's lowest bit, so the order of the adds is the answer"
        );
        assert_eq!(
            split_function(summed_stepping("v10 = imul v9, v9", "v20 = iadd v5, v11\n    jump block1(v14, v20)")),
            (1, vec![0, 14, 55, 506]),
            "a latch that adds one to the counter again steps the same counter the exit test reads"
        );
    }
}

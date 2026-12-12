use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{Block, BlockArg, BlockCall, Function, Inst, InstBuilder, InstructionData, Opcode, Value, ValueDef};

fn is_constant(func: &Function, v: Value) -> bool {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(v)) else { return false };
    func.dfg.insts[inst].opcode() == Opcode::Iconst
}

fn equality(func: &Function, cond: Value) -> Option<(Value, Value, bool)> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(cond)) else { return None };
    let InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond } = func.dfg.insts[inst] else { return None };
    let equal = match cond {
        IntCC::Equal => true,
        IntCC::NotEqual => false,
        _ => return None,
    };
    let (a, b) = (func.dfg.resolve_aliases(a), func.dfg.resolve_aliases(b));
    match (is_constant(func, a), is_constant(func, b)) {
        (false, true) => Some((a, b, equal)),
        (true, false) => Some((b, a, equal)),
        _ => None,
    }
}

fn pass_as(func: &mut Function, mut call: BlockCall, name: Value, constant: Value) -> usize {
    let given: Vec<BlockArg> = call.args(&func.dfg.value_lists).collect();
    let passed: Vec<BlockArg> = given
        .iter()
        .map(|&arg| match arg {
            BlockArg::Value(v) if func.dfg.resolve_aliases(v) == name => BlockArg::Value(constant),
            other => other,
        })
        .collect();
    let changed = given.iter().zip(&passed).filter(|(a, b)| a != b).count();
    let mut next = passed.into_iter();
    call.update_args(&mut func.dfg.value_lists, |_| next.next().expect("one argument for each argument"));
    changed
}

pub fn pass_known_constants(func: &mut Function) -> usize {
    let mut passed = 0;
    let blocks: Vec<_> = func.layout.blocks().collect();
    for block in blocks {
        let Some(last) = func.layout.last_inst(block) else { continue };
        let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { continue };
        let Some((name, constant, equal)) = equality(func, arg) else { continue };
        passed += pass_as(func, if equal { taken } else { otherwise }, name, constant);
    }
    passed
}

fn constant_number(func: &Function, arg: BlockArg) -> Option<i64> {
    let BlockArg::Value(v) = arg else { return None };
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(v)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn calls_into(func: &Function, cfg: &ControlFlowGraph, block: Block) -> Option<Vec<(Inst, usize)>> {
    let pool = &func.dfg.value_lists;
    let mut calls = Vec::new();
    let mut seen = HashSet::default();
    for pred in cfg.pred_iter(block) {
        if !seen.insert(pred.inst) {
            continue;
        }
        match func.dfg.insts[pred.inst] {
            InstructionData::Jump { destination, .. } if destination.block(pool) == block => calls.push((pred.inst, 0)),
            InstructionData::Brif { blocks: [taken, otherwise], .. } => {
                if taken.block(pool) == block {
                    calls.push((pred.inst, 0));
                }
                if otherwise.block(pool) == block {
                    calls.push((pred.inst, 1));
                }
            }
            _ => return None,
        }
    }
    Some(calls)
}

fn call_at(func: &Function, inst: Inst, side: usize) -> BlockCall {
    match func.dfg.insts[inst] {
        InstructionData::Jump { destination, .. } => destination,
        InstructionData::Brif { blocks, .. } => blocks[side],
        _ => unreachable!("a way into a block is a jump or a brif"),
    }
}

fn quiet_load(func: &Function, inst: Inst) -> bool {
    let data = &func.dfg.insts[inst];
    matches!(
        data.opcode(),
        Opcode::Load | Opcode::Uload8 | Opcode::Sload8 | Opcode::Uload16 | Opcode::Sload16 | Opcode::Uload32 | Opcode::Sload32
    ) && data.memflags().is_some_and(|flags| func.dfg.mem_flags[flags].trap_code().is_none())
}

fn pure(func: &Function, inst: Inst) -> bool {
    if quiet_load(func, inst) {
        return true;
    }
    let opcode = func.dfg.insts[inst].opcode();
    !(opcode.can_load()
        || opcode.can_store()
        || opcode.can_trap()
        || opcode.is_call()
        || opcode.is_branch()
        || opcode.is_terminator()
        || opcode.other_side_effects())
}

fn read_params(func: &Function, cfg: &ControlFlowGraph) -> HashSet<Value> {
    let mut read: HashSet<Value> = HashSet::default();
    let mut waiting: Vec<Value> = Vec::new();
    let mut flows: HashMap<Value, Vec<Value>> = HashMap::default();
    for block in func.layout.blocks() {
        if Some(block) == func.layout.entry_block() || calls_into(func, cfg, block).is_none() {
            waiting.extend(func.dfg.block_params(block).iter().copied());
        }
        for inst in func.layout.block_insts(block) {
            if !pure(func, inst) {
                waiting.extend(func.dfg.inst_args(inst).iter().copied());
            }
            for call in func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables) {
                let target = call.block(&func.dfg.value_lists);
                for (arg, &param) in call.args(&func.dfg.value_lists).zip(func.dfg.block_params(target)) {
                    if let BlockArg::Value(value) = arg {
                        flows.entry(param).or_default().push(value);
                    }
                }
            }
        }
    }
    while let Some(value) = waiting.pop() {
        let value = func.dfg.resolve_aliases(value);
        if !read.insert(value) {
            continue;
        }
        match func.dfg.value_def(value) {
            ValueDef::Result(inst, _) if pure(func, inst) => waiting.extend(func.dfg.inst_args(inst).iter().copied()),
            ValueDef::Param(..) => waiting.extend(flows.get(&value).into_iter().flatten().copied()),
            _ => {}
        }
    }
    read
}

pub fn drop_unread_params(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let read = read_params(func, &cfg);
    let blocks: Vec<Block> = func.layout.blocks().collect();
    let mut dropped = 0;
    for block in blocks {
        let params: Vec<Value> = func.dfg.block_params(block).to_vec();
        if params.iter().all(|param| read.contains(param)) {
            continue;
        }
        let calls = calls_into(func, &cfg, block).expect("a block with an unread parameter is entered only by jumps and brifs");
        for at in (0..params.len()).rev().filter(|&at| !read.contains(&params[at])) {
            for &(inst, side) in &calls {
                let old = call_at(func, inst, side);
                let target = old.block(&func.dfg.value_lists);
                let kept: Vec<BlockArg> = old.args(&func.dfg.value_lists).enumerate().filter(|&(i, _)| i != at).map(|(_, arg)| arg).collect();
                let call = BlockCall::new(target, kept, &mut func.dfg.value_lists);
                match &mut func.dfg.insts[inst] {
                    InstructionData::Jump { destination, .. } => *destination = call,
                    InstructionData::Brif { blocks, .. } => blocks[side] = call,
                    _ => unreachable!("a way into a block is a jump or a brif"),
                }
            }
            func.dfg.remove_block_param(params[at]);
            dropped += 1;
        }
    }
    let unread: Vec<Inst> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| pure(func, inst) && func.dfg.inst_results(inst).iter().all(|result| !read.contains(result)))
        .collect();
    for inst in unread {
        func.layout.remove_inst(inst);
    }
    dropped
}

pub fn settle_constant_params(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let entry = func.layout.entry_block();
    let blocks: Vec<Block> = func.layout.blocks().filter(|&b| Some(b) != entry).collect();
    let mut settled = 0;
    for block in blocks {
        let Some(calls) = calls_into(func, &cfg, block) else { continue };
        if calls.is_empty() {
            continue;
        }
        let params: Vec<Value> = func.dfg.block_params(block).to_vec();
        for at in (0..params.len()).rev() {
            let numbers: Vec<Option<i64>> = calls.iter().map(|&(inst, side)| call_at(func, inst, side).args(&func.dfg.value_lists).nth(at).and_then(|arg| constant_number(func, arg))).collect();
            let Some(Some(number)) = numbers.first().copied() else { continue };
            if numbers.iter().any(|&n| n != Some(number)) {
                continue;
            }
            let param = params[at];
            let ty = func.dfg.value_type(param);
            let first = func.layout.first_inst(block).expect("a block ends in a branch");
            let value = FuncCursor::new(func).at_inst(first).ins().iconst(ty, number);
            for &(inst, side) in &calls {
                let old = call_at(func, inst, side);
                let target = old.block(&func.dfg.value_lists);
                let kept: Vec<BlockArg> = old.args(&func.dfg.value_lists).enumerate().filter(|&(i, _)| i != at).map(|(_, arg)| arg).collect();
                let call = BlockCall::new(target, kept, &mut func.dfg.value_lists);
                match &mut func.dfg.insts[inst] {
                    InstructionData::Jump { destination, .. } => *destination = call,
                    InstructionData::Brif { blocks, .. } => blocks[side] = call,
                    _ => unreachable!("a way into a block is a jump or a brif"),
                }
            }
            func.dfg.remove_block_param(param);
            func.dfg.change_to_alias(param, value);
            settled += 1;
        }
    }
    settled
}

pub fn share_splits(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let order: Vec<Block> = domtree.cfg_rpo().copied().collect();
    let mut first: HashMap<Value, Inst> = HashMap::default();
    let mut shared = Vec::new();
    for block in order {
        for inst in func.layout.block_insts(block) {
            let InstructionData::Unary { opcode: Opcode::Isplit, arg } = func.dfg.insts[inst] else { continue };
            let arg = func.dfg.resolve_aliases(arg);
            match first.get(&arg) {
                Some(&earlier) if domtree.dominates(earlier, inst, &func.layout) => shared.push((inst, earlier)),
                _ => {
                    first.insert(arg, inst);
                }
            }
        }
    }
    for &(inst, earlier) in &shared {
        let old: Vec<Value> = func.dfg.inst_results(inst).to_vec();
        let new: Vec<Value> = func.dfg.inst_results(earlier).to_vec();
        func.dfg.detach_inst_results(inst);
        for (dest, src) in old.into_iter().zip(new) {
            func.dfg.change_to_alias(dest, src);
        }
        func.layout.remove_inst(inst);
    }
    shared.len()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::drop_unread_params;

    fn answer(func: &Function, arg: i64) -> i64 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name(&func.name.to_string(), &[DataValue::I64(arg)]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn carried(returned: &str) -> (usize, usize, i64) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    jump block1(v1, v0)

block1(v2: i64, v3: i64):
    v4 = iconst.i64 1
    v5 = iadd v2, v4
    v6 = iadd v3, v4
    v7 = iconst.i64 10
    v8 = icmp ult v5, v7
    brif v8, block1(v5, v6), block2(v5, v6)

block2(v9: i64, v10: i64):
    return {returned}
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let before = answer(&func, 100);
        let dropped = drop_unread_params(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function without its unread parameters passes the verifier");
        let after = answer(&func, 100);
        assert_eq!(after, before, "dropping unread parameters keeps the answer");
        let params = func.layout.blocks().map(|block| func.dfg.block_params(block).len()).sum();
        (dropped, params, after)
    }

    fn loads_left(flags: &str) -> (usize, i64) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
    ss0 = explicit_slot 8

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    v2 = load.i64 {flags} v1
    v3 = iconst.i64 1
    v4 = iadd v0, v3
    return v4
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        drop_unread_params(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function without its unread loads passes the verifier");
        let loads = func
            .layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == cranelift_codegen::ir::Opcode::Load)
            .count();
        (loads, answer(&func, 41))
    }

    #[test]
    fn a_load_that_cannot_trap_and_is_never_read_is_dropped_and_one_that_can_trap_is_kept() {
        assert_eq!(loads_left("notrap"), (0, 42), "nothing reads the loaded value and the load cannot trap");
        assert_eq!(loads_left("heap_oob"), (1, 42), "a load that can trap stays even though nothing reads it");
    }

    #[test]
    fn a_value_carried_around_a_loop_only_to_step_itself_is_dropped_and_one_returned_after_the_loop_is_kept() {
        assert_eq!(carried("v9"), (2, 3, 10), "the second value only steps itself and leaves unread");
        assert_eq!(carried("v10"), (1, 4, 110), "the second value is returned and only the first leaves unread");
    }
}

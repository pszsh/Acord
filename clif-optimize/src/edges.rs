use std::collections::HashMap;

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
    let mut seen = std::collections::HashSet::new();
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
    let mut first: HashMap<Value, Inst> = HashMap::new();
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

fn passed_in(text: &str) -> Result<(usize, Vec<bool>), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let passed = pass_known_constants(&mut func);
    let entry = func.layout.entry_block().expect("the function has a block");
    let last = func.layout.last_inst(entry).expect("the entry block ends in a branch");
    let InstructionData::Brif { blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { return Err(format!("{text}: the entry block does not end in brif")) };
    let constants = [taken, otherwise]
        .iter()
        .map(|call| call.args(&func.dfg.value_lists).next().is_some_and(|arg| matches!(arg, BlockArg::Value(v) if is_constant(&func, v))))
        .collect();
    Ok((passed, constants))
}

fn taken_edge_passes_the_constant(compare: &str) -> Result<(), String> {
    let text = format!(
        "function u0:0(i64) -> i64 {{\nblock0(v0: i64):\n    v1 = iconst.i64 1\n    v2 = icmp {compare} v0, v1\n    brif v2, block1(v0), block2(v0)\nblock1(v3: i64):\n    return v3\nblock2(v4: i64):\n    return v4\n}}\n"
    );
    let got = passed_in(&text);
    match got == Ok((1, vec![true, false])) {
        true => Ok(()),
        false => Err(format!("icmp {compare}: got {got:?} (arguments passed as the constant, whether each edge passes it), wanted Ok((1, [true, false]))")),
    }
}

#[sapling::seed(pass_known_constants)]
fn the_edge_a_branch_takes_when_a_value_equals_a_constant_passes_the_constant() -> Result<(), String> {
    taken_edge_passes_the_constant("eq")
}

#[sapling::breaks(the_edge_a_branch_takes_when_a_value_equals_a_constant_passes_the_constant)]
fn a_branch_on_less_than_passes_the_value_itself() -> Result<(), String> {
    taken_edge_passes_the_constant("slt")
}

fn params_and_splits_left(text: &str) -> Result<(usize, usize), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    settle_constant_params(&mut func);
    share_splits(&mut func);
    let entry = func.layout.entry_block();
    let params = func.layout.blocks().filter(|&block| Some(block) != entry).map(|block| func.dfg.block_params(block).len()).sum();
    let splits = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Isplit).count();
    Ok((params, splits))
}

fn flag_loop(back: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\nblock0(v0: i64):\n    v1 = iconst.i64 1\n    jump block1(v1, v0)\nblock1(v2: i64, v3: i64):\n    v4 = iconst.i64 {back}\n    v5 = iconst.i64 -1\n    v6 = iadd v3, v5\n    brif v6, block1(v4, v6), block2\nblock2:\n    return v2\n}}\n"
    )
}

fn the_flag_settles(back: &str) -> Result<(), String> {
    let got = params_and_splits_left(&flag_loop(back));
    match got == Ok((1, 0)) {
        true => Ok(()),
        false => Err(format!("a loop given 1 on the way in and {back} on the way back: got {got:?} (block parameters, splits), wanted Ok((1, 0))")),
    }
}

#[sapling::seed(settle_constant_params)]
fn a_block_parameter_every_way_in_gives_the_same_number_becomes_that_number() -> Result<(), String> {
    the_flag_settles("1")
}

#[sapling::breaks(a_block_parameter_every_way_in_gives_the_same_number_becomes_that_number)]
fn a_block_parameter_given_two_numbers_stays() -> Result<(), String> {
    the_flag_settles("0")
}

fn split_twice(second_in: &str) -> String {
    let (below, beside) = match second_in {
        "below" => ("    v5, v6 = isplit v1\n", ""),
        _ => ("", "    v5, v6 = isplit v1\n"),
    };
    format!(
        "function u0:0(i64, i64) -> i64 {{\nblock0(v0: i64, v10: i64):\n    v1 = load.i128 notrap aligned v0\n    brif v10, block1, block2\nblock1:\n    v3, v4 = isplit v1\n{below}    return v3\nblock2:\n{beside}    v7 = iconst.i64 0\n    return v7\n}}\n"
    )
}

fn one_split_left(second_in: &str) -> Result<(), String> {
    let got = params_and_splits_left(&split_twice(second_in));
    match got == Ok((0, 1)) {
        true => Ok(()),
        false => Err(format!("a pair split twice, the second {second_in} the first: got {got:?} (block parameters, splits), wanted Ok((0, 1))")),
    }
}

#[sapling::seed(share_splits)]
fn a_pair_split_again_below_its_first_split_shares_it() -> Result<(), String> {
    one_split_left("below")
}

#[sapling::breaks(a_pair_split_again_below_its_first_split_shares_it)]
fn a_pair_split_on_both_sides_of_a_branch_keeps_both() -> Result<(), String> {
    one_split_left("beside")
}

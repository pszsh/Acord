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

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{Block, BlockArg, Function, Inst, InstructionData, Opcode, Type, Value, ValueDef};
use cranelift_codegen::loop_analysis::{Loop, LoopAnalysis};

use crate::demote::{demotable, demote};

const PEELED_PASSES: usize = 16;
const PEELED_SIZE: usize = 640;

struct Counted {
    header: Block,
    blocks: Vec<Block>,
    passes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Anchor {
    base: Option<Value>,
    offset: i128,
}

#[derive(Clone, Copy)]
struct Induction {
    start: Anchor,
    step: i128,
    next: Value,
}

#[derive(Clone, Copy)]
enum Term {
    Fixed(Anchor),
    Before(Induction),
    After(Induction),
}

#[derive(Clone, Copy)]
enum Test {
    Compare(IntCC, Term, Term),
    Differs(Term, Term),
}

pub(crate) struct Peeled {
    pub before: Function,
    pub headers: Vec<Block>,
}

pub(crate) fn peel_counted_loops(func: &mut Function) -> Option<Peeled> {
    func.dfg.resolve_all_aliases();
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(func, &cfg, &domtree);
    let counted: Vec<Counted> = innermost(&loops).into_iter().filter_map(|lp| counted(func, &domtree, &loops, lp)).collect();
    if counted.is_empty() {
        return None;
    }
    let before = func.clone();
    for found in &counted {
        let members: HashSet<Block> = found.blocks.iter().copied().collect();
        carry_out_through_slots(func, &members);
        for _ in 0..found.passes {
            peel_once(func, found.header, &found.blocks, &members);
        }
    }
    Some(Peeled { before, headers: counted.into_iter().map(|found| found.header).collect() })
}

pub(crate) fn innermost(loops: &LoopAnalysis) -> Vec<Loop> {
    let parents: HashSet<Loop> = loops.loops().filter_map(|lp| loops.loop_parent(lp)).collect();
    loops.loops().filter(|lp| !parents.contains(lp)).collect()
}

fn constant(func: &Function, value: Value) -> Option<i128> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(value) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(signed(imm.bits() as i128, func.dfg.value_type(value))),
        _ => None,
    }
}

fn anchored(func: &Function, value: Value, members: &HashSet<Block>) -> Option<Anchor> {
    if let Some(offset) = constant(func, value) {
        return Some(Anchor { base: None, offset });
    }
    let shifted = |anchor: Anchor, by: i128| Anchor { base: anchor.base, offset: anchor.offset + by };
    if let ValueDef::Result(inst, _) = func.dfg.value_def(value) {
        match func.dfg.insts[inst] {
            InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } => {
                if let Some(k) = constant(func, b) {
                    return anchored(func, a, members).map(|anchor| shifted(anchor, k));
                }
                if let Some(k) = constant(func, a) {
                    return anchored(func, b, members).map(|anchor| shifted(anchor, k));
                }
            }
            InstructionData::Binary { opcode: Opcode::Isub, args: [a, b] } => {
                if let Some(k) = constant(func, b) {
                    return anchored(func, a, members).map(|anchor| shifted(anchor, -k));
                }
            }
            _ => {}
        }
    }
    (!members.contains(&defined_in(func, value))).then_some(Anchor { base: Some(value), offset: 0 })
}

fn signed(bits: i128, ty: Type) -> i128 {
    let width = ty.bits().clamp(1, 64);
    let shift = 128 - width;
    (bits << shift) >> shift
}

fn unsigned(bits: i128, ty: Type) -> i128 {
    let width = ty.bits().clamp(1, 64);
    bits & ((1i128 << width) - 1)
}

fn block_arg_value(arg: BlockArg) -> Option<Value> {
    match arg {
        BlockArg::Value(value) => Some(value),
        _ => None,
    }
}

fn edges_into(func: &Function, from: Block, to: Block) -> Vec<Vec<BlockArg>> {
    let Some(last) = func.layout.last_inst(from) else { return Vec::new() };
    let pool = &func.dfg.value_lists;
    func.dfg.insts[last]
        .branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)
        .iter()
        .filter(|call| call.block(pool) == to)
        .map(|call| call.args(pool).collect())
        .collect()
}

fn inductions(func: &Function, header: Block, members: &HashSet<Block>) -> HashMap<Value, Induction> {
    let params = func.dfg.block_params(header).to_vec();
    let mut entering: Vec<Vec<BlockArg>> = Vec::new();
    let mut returning: Vec<Vec<BlockArg>> = Vec::new();
    for block in func.layout.blocks() {
        let calls = edges_into(func, block, header);
        match members.contains(&block) {
            true => returning.extend(calls),
            false => entering.extend(calls),
        }
    }
    let mut found = HashMap::default();
    if entering.is_empty() || returning.is_empty() {
        return found;
    }
    for (at, &param) in params.iter().enumerate() {
        let ty = func.dfg.value_type(param);
        if !ty.is_int() || ty.bits() > 64 {
            continue;
        }
        let starts: Vec<Option<Anchor>> =
            entering.iter().map(|args| block_arg_value(args[at]).and_then(|value| anchored(func, value, members))).collect();
        let Some(start) = starts[0] else { continue };
        if starts.iter().any(|&other| other != Some(start)) {
            continue;
        }
        let nexts: Vec<Option<Value>> = returning.iter().map(|args| block_arg_value(args[at])).collect();
        let Some(next) = nexts[0] else { continue };
        if nexts.iter().any(|&other| other != Some(next)) {
            continue;
        }
        let ValueDef::Result(inst, _) = func.dfg.value_def(next) else { continue };
        let step = match func.dfg.insts[inst] {
            InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } if a == param => constant(func, b),
            InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } if b == param => constant(func, a),
            InstructionData::Binary { opcode: Opcode::Isub, args: [a, b] } if a == param => constant(func, b).map(|k| -k),
            _ => None,
        };
        if let Some(step) = step {
            found.insert(param, Induction { start, step, next });
        }
    }
    found
}

fn term(func: &Function, value: Value, inductions: &HashMap<Value, Induction>, members: &HashSet<Block>) -> Option<Term> {
    if let Some(&induction) = inductions.get(&value) {
        return Some(Term::Before(induction));
    }
    if let Some(&induction) = inductions.values().find(|induction| induction.next == value) {
        return Some(Term::After(induction));
    }
    anchored(func, value, members).map(Term::Fixed)
}

fn test_of(func: &Function, cond: Value, inductions: &HashMap<Value, Induction>, members: &HashSet<Block>) -> Option<Test> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(cond) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond } => {
            Some(Test::Compare(cond, term(func, a, inductions, members)?, term(func, b, inductions, members)?))
        }
        InstructionData::Binary { opcode: Opcode::Isub | Opcode::Bxor, args: [a, b] } => {
            Some(Test::Differs(term(func, a, inductions, members)?, term(func, b, inductions, members)?))
        }
        _ => None,
    }
}

fn value_at(term: Term, pass: i128) -> Anchor {
    let stepped = |induction: Induction, passes: i128| Anchor {
        base: induction.start.base,
        offset: induction.start.offset + passes * induction.step,
    };
    match term {
        Term::Fixed(anchor) => anchor,
        Term::Before(induction) => stepped(induction, pass),
        Term::After(induction) => stepped(induction, pass + 1),
    }
}

fn holds(test: Test, pass: i128, ty: Type) -> Option<bool> {
    let (a, b) = match test {
        Test::Differs(a, b) | Test::Compare(_, a, b) => (value_at(a, pass), value_at(b, pass)),
    };
    if a.base != b.base {
        return None;
    }
    let symbolic = a.base.is_some();
    let (a, b) = (a.offset, b.offset);
    Some(match test {
        Test::Differs(..) => unsigned(a, ty) != unsigned(b, ty),
        Test::Compare(IntCC::Equal, ..) => unsigned(a, ty) == unsigned(b, ty),
        Test::Compare(IntCC::NotEqual, ..) => unsigned(a, ty) != unsigned(b, ty),
        Test::Compare(..) if symbolic => return None,
        Test::Compare(cc, ..) => {
            let (sa, sb) = (signed(a, ty), signed(b, ty));
            let (ua, ub) = (unsigned(a, ty), unsigned(b, ty));
            match cc {
                IntCC::Equal => ua == ub,
                IntCC::NotEqual => ua != ub,
                IntCC::SignedLessThan => sa < sb,
                IntCC::SignedLessThanOrEqual => sa <= sb,
                IntCC::SignedGreaterThan => sa > sb,
                IntCC::SignedGreaterThanOrEqual => sa >= sb,
                IntCC::UnsignedLessThan => ua < ub,
                IntCC::UnsignedLessThanOrEqual => ua <= ub,
                IntCC::UnsignedGreaterThan => ua > ub,
                IntCC::UnsignedGreaterThanOrEqual => ua >= ub,
            }
        }
    })
}

fn tested_type(func: &Function, cond: Value) -> Option<Type> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(cond) else { return None };
    let args = func.dfg.inst_args(inst);
    args.first().map(|&arg| func.dfg.value_type(arg))
}

fn leaves_loop(func: &Function, block: Block, members: &HashSet<Block>) -> Option<(Value, bool)> {
    let last = func.layout.last_inst(block)?;
    let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { return None };
    let pool = &func.dfg.value_lists;
    let (exit, exits_when) = match (members.contains(&taken.block(pool)), members.contains(&otherwise.block(pool))) {
        (false, true) => (taken.block(pool), true),
        (true, false) => (otherwise.block(pool), false),
        _ => return None,
    };
    (!func.layout.is_cold(exit)).then_some((arg, exits_when))
}

fn counted(func: &Function, domtree: &DominatorTree, loops: &LoopAnalysis, lp: Loop) -> Option<Counted> {
    let header = loops.loop_header(lp);
    let blocks: Vec<Block> = func.layout.blocks().filter(|&block| loops.innermost_loop(block) == Some(lp)).collect();
    let members: HashSet<Block> = blocks.iter().copied().collect();
    let size: usize = blocks.iter().map(|&block| func.layout.block_insts(block).count()).sum();
    let peelable = blocks.iter().flat_map(|&block| func.layout.block_insts(block)).all(|inst| {
        !matches!(
            func.dfg.insts[inst].opcode(),
            Opcode::BrTable | Opcode::TryCall | Opcode::TryCallIndirect | Opcode::Return | Opcode::ReturnCall | Opcode::ReturnCallIndirect
        )
    });
    if !peelable || carried_out(func, &members).iter().any(|&value| !demotable(func, value)) {
        return None;
    }
    let latches: Vec<Block> = blocks.iter().copied().filter(|&block| !edges_into(func, block, header).is_empty()).collect();
    let inductions = inductions(func, header, &members);
    if inductions.is_empty() {
        return None;
    }
    let mut passes: Option<usize> = None;
    for &block in &blocks {
        if !latches.iter().all(|&latch| domtree.block_dominates(block, latch)) {
            continue;
        }
        let Some((cond, exits_when)) = leaves_loop(func, block, &members) else { continue };
        let Some(test) = test_of(func, cond, &inductions, &members) else { continue };
        let Some(ty) = tested_type(func, cond) else { continue };
        if let Some(pass) = (0..PEELED_PASSES).find(|&pass| holds(test, pass as i128, ty) == Some(exits_when)) {
            passes = Some(passes.map_or(pass + 1, |known| known.min(pass + 1)));
        }
    }
    let passes = passes?;
    (passes * size <= PEELED_SIZE).then_some(Counted { header, blocks, passes })
}

fn defined_in(func: &Function, value: Value) -> Block {
    match func.dfg.value_def(value) {
        ValueDef::Result(inst, _) => func.layout.inst_block(inst).expect("a used value's instruction is placed"),
        ValueDef::Param(block, _) => block,
        other => panic!("a carried value is a result or a parameter, not {other:?}"),
    }
}

fn outside_uses(func: &Function, members: &HashSet<Block>) -> Vec<(Inst, Value)> {
    let mut found = Vec::new();
    for block in func.layout.blocks().filter(|block| !members.contains(block)) {
        for inst in func.layout.block_insts(block) {
            for value in func.dfg.inst_values(inst) {
                if matches!(func.dfg.value_def(value), ValueDef::Result(..) | ValueDef::Param(..))
                    && members.contains(&defined_in(func, value))
                {
                    found.push((inst, value));
                }
            }
        }
    }
    found
}

fn carried_out(func: &Function, members: &HashSet<Block>) -> Vec<Value> {
    let mut values: Vec<Value> = outside_uses(func, members).into_iter().map(|(_, value)| value).collect();
    values.sort();
    values.dedup();
    values
}

fn carry_out_through_slots(func: &mut Function, members: &HashSet<Block>) {
    let mut readers: HashMap<Value, Vec<Inst>> = HashMap::default();
    for (inst, value) in outside_uses(func, members) {
        let found = readers.entry(value).or_default();
        if !found.contains(&inst) {
            found.push(inst);
        }
    }
    for value in carried_out(func, members) {
        demote(func, value, &readers[&value]);
    }
}

fn peel_once(func: &mut Function, header: Block, blocks: &[Block], members: &HashSet<Block>) {
    let mut block_of: HashMap<Block, Block> = HashMap::default();
    let mut value_of: HashMap<Value, Value> = HashMap::default();
    for &block in blocks {
        let copy = func.dfg.make_block();
        func.layout.insert_block(copy, header);
        if func.layout.is_cold(block) {
            func.layout.set_cold(copy);
        }
        for param in func.dfg.block_params(block).to_vec() {
            let ty = func.dfg.value_type(param);
            value_of.insert(param, func.dfg.append_block_param(copy, ty));
        }
        block_of.insert(block, copy);
    }
    let mut copied: Vec<Inst> = Vec::new();
    for &block in blocks {
        let insts: Vec<Inst> = func.layout.block_insts(block).collect();
        for inst in insts {
            let copy = func.dfg.clone_inst(inst);
            func.layout.append_inst(copy, block_of[&block]);
            let pairs: Vec<(Value, Value)> =
                func.dfg.inst_results(inst).iter().copied().zip(func.dfg.inst_results(copy).iter().copied()).collect();
            value_of.extend(pairs);
            copied.push(copy);
        }
    }
    for &inst in &copied {
        func.dfg.map_inst_values(inst, |value| value_of.get(&value).copied().unwrap_or(value));
        let dfg = &mut func.dfg;
        let pool = &mut dfg.value_lists;
        for call in dfg.insts[inst].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables) {
            *call = call.deep_clone(pool);
            let target = call.block(pool);
            if target != header && let Some(&copy) = block_of.get(&target) {
                call.set_block(copy, pool);
            }
        }
    }
    let copies: HashSet<Block> = block_of.values().copied().collect();
    let entering: Vec<Block> =
        func.layout.blocks().filter(|block| !members.contains(block) && !copies.contains(block)).collect();
    let header_copy = block_of[&header];
    for block in entering {
        let Some(last) = func.layout.last_inst(block) else { continue };
        let dfg = &mut func.dfg;
        let pool = &mut dfg.value_lists;
        for call in dfg.insts[last].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables) {
            if call.block(pool) == header {
                call.set_block(header_copy, pool);
            }
        }
    }
}

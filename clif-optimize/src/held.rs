use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::{
    Block, BlockArg, Function, Inst, InstBuilder, InstructionData, MemFlagsData, Opcode, StackSlot, StackSlotData,
    StackSlotKind, Type, Value, ValueDef, types,
};
use cranelift_codegen::loop_analysis::{Loop, LoopAnalysis};

use crate::demote::{slot_type, stored};
use crate::forward::{access_bytes, address_of, immediate_offset};
use crate::peel::innermost;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoAlias {
    pub param: usize,
    pub read_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Place {
    address: Value,
    offset: i64,
    ty: Type,
}

impl Place {
    fn overlaps(self, offset: i64, bytes: i64) -> bool {
        offset < self.offset + i64::from(self.ty.bytes()) && self.offset < offset + bytes
    }

    fn covered_by(self, offset: i64, bytes: i64) -> bool {
        offset <= self.offset && self.offset + i64::from(self.ty.bytes()) <= offset + bytes
    }
}

struct Held {
    place: Place,
    flags: MemFlagsData,
    accesses: Vec<Inst>,
    stored: bool,
}

#[derive(Clone, Copy)]
struct Edge {
    inst: Inst,
    at: usize,
}

struct Plan {
    entering: Vec<Edge>,
    exits: Vec<Edge>,
    held: Vec<Held>,
}

struct Shape {
    header: Block,
    members: HashSet<Block>,
    entering_args: Vec<Vec<BlockArg>>,
    back_args: Vec<Vec<BlockArg>>,
}

pub(crate) fn hold_loop_memory(func: &mut Function, no_alias: &[NoAlias]) -> usize {
    if no_alias.is_empty() {
        return 0;
    }
    let mut held = 0;
    while let Some(plan) = next_plan(func, no_alias) {
        held += plan.held.len();
        apply(func, &plan);
    }
    held
}

fn next_plan(func: &mut Function, no_alias: &[NoAlias]) -> Option<Plan> {
    func.dfg.resolve_all_aliases();
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(func, &cfg, &domtree);
    let based = based_on(func, no_alias);
    let provenance = Provenance {
        free: params_bits(no_alias, |_| true) & !escaped(func, &based),
        loaded: loaded_from_memory(func, &based),
        based,
    };
    let writable = params_bits(no_alias, |param| !param.read_only);
    innermost(&loops).into_iter().find_map(|lp| plan(func, &cfg, &domtree, &loops, lp, &provenance, writable))
}

struct Provenance {
    based: HashMap<Value, u64>,
    free: u64,
    loaded: HashSet<Value>,
}

impl Provenance {
    fn bits(&self, value: Value) -> u64 {
        self.based.get(&value).copied().unwrap_or(0)
    }
}

fn pointer_operands(func: &Function, based: &HashMap<Value, u64>, inst: Inst) -> Vec<Value> {
    let args = func.dfg.inst_args(inst);
    let based_args: Vec<Value> = args.iter().copied().filter(|arg| based.contains_key(arg)).collect();
    match func.dfg.insts[inst].opcode() {
        Opcode::Iadd | Opcode::Isub if based_args.len() == 1 => based_args,
        _ => args.to_vec(),
    }
}

fn numbers_only(opcode: Opcode) -> bool {
    matches!(
        opcode,
        Opcode::Ishl
            | Opcode::Ushr
            | Opcode::Sshr
            | Opcode::Imul
            | Opcode::Udiv
            | Opcode::Sdiv
            | Opcode::Urem
            | Opcode::Srem
            | Opcode::Icmp
    )
}

fn loaded_from_memory(func: &Function, based: &HashMap<Value, u64>) -> HashSet<Value> {
    let mut loaded: HashSet<Value> = HashSet::default();
    loop {
        let mut grew = false;
        for block in func.layout.blocks() {
            for inst in func.layout.block_insts(block) {
                let opcode = func.dfg.insts[inst].opcode();
                let source = opcode.can_load()
                    || opcode.is_call()
                    || !numbers_only(opcode) && pointer_operands(func, based, inst).iter().any(|arg| loaded.contains(arg));
                if source {
                    for &result in func.dfg.inst_results(inst) {
                        grew |= loaded.insert(result);
                    }
                }
                let pool = &func.dfg.value_lists;
                for call in func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables) {
                    let params = func.dfg.block_params(call.block(pool));
                    for (&param, arg) in params.iter().zip(call.args(pool)) {
                        match arg {
                            BlockArg::Value(value) if !loaded.contains(&value) => {}
                            _ => grew |= loaded.insert(param),
                        }
                    }
                }
            }
        }
        if !grew {
            return loaded;
        }
    }
}

fn params_bits(no_alias: &[NoAlias], keep: impl Fn(&NoAlias) -> bool) -> u64 {
    no_alias.iter().take(64).enumerate().filter(|(_, param)| keep(param)).fold(0, |bits, (bit, _)| bits | 1 << bit)
}

fn widen(based: &mut HashMap<Value, u64>, value: Value, bits: u64) -> bool {
    let entry = based.entry(value).or_insert(0);
    let before = *entry;
    *entry |= bits;
    *entry != before
}

fn based_on(func: &Function, no_alias: &[NoAlias]) -> HashMap<Value, u64> {
    let mut based: HashMap<Value, u64> = HashMap::default();
    let Some(entry) = func.layout.entry_block() else { return based };
    let entry_params = func.dfg.block_params(entry);
    for (bit, param) in no_alias.iter().take(64).enumerate() {
        based.insert(entry_params[param.param], 1 << bit);
    }
    loop {
        let mut grew = false;
        for block in func.layout.blocks() {
            for inst in func.layout.block_insts(block) {
                let opcode = func.dfg.insts[inst].opcode();
                if !opcode.can_load() && !opcode.is_call() {
                    let bits = func.dfg.inst_args(inst).iter().fold(0, |bits, arg| bits | based.get(arg).copied().unwrap_or(0));
                    if bits != 0 {
                        for &result in func.dfg.inst_results(inst) {
                            grew |= widen(&mut based, result, bits);
                        }
                    }
                }
                let pool = &func.dfg.value_lists;
                for call in func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables) {
                    let params = func.dfg.block_params(call.block(pool));
                    for (&param, arg) in params.iter().zip(call.args(pool)) {
                        if let BlockArg::Value(value) = arg
                            && let Some(&bits) = based.get(&value)
                        {
                            grew |= widen(&mut based, param, bits);
                        }
                    }
                }
            }
        }
        if !grew {
            return based;
        }
    }
}

fn escaped(func: &Function, based: &HashMap<Value, u64>) -> u64 {
    let bits = |value: &Value| based.get(value).copied().unwrap_or(0);
    let mut escaped = 0;
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            let opcode = func.dfg.insts[inst].opcode();
            escaped |= match func.dfg.insts[inst] {
                InstructionData::Store { args: [value, _], .. } => bits(&value),
                _ if opcode.is_call() || opcode.is_return() || opcode.can_store() => {
                    func.dfg.inst_args(inst).iter().fold(0, |all, value| all | bits(value))
                }
                _ => 0,
            };
        }
    }
    escaped
}

fn edges_into(func: &Function, from: Block, to: Block) -> Vec<(Edge, Vec<BlockArg>)> {
    let Some(last) = func.layout.last_inst(from) else { return Vec::new() };
    let pool = &func.dfg.value_lists;
    func.dfg.insts[last]
        .branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)
        .iter()
        .enumerate()
        .filter(|(_, call)| call.block(pool) == to)
        .map(|(at, call)| (Edge { inst: last, at }, call.args(pool).collect()))
        .collect()
}

impl Shape {
    fn invariant(&self, func: &Function, value: Value) -> Option<Value> {
        match func.dfg.value_def(value) {
            ValueDef::Result(inst, _) => (!self.members.contains(&func.layout.inst_block(inst)?)).then_some(value),
            ValueDef::Param(block, at) if block == self.header => {
                if self.back_args.iter().any(|args| args[at] != BlockArg::Value(value)) {
                    return None;
                }
                let BlockArg::Value(start) = self.entering_args.first()?[at] else { return None };
                self.entering_args.iter().all(|args| args[at] == BlockArg::Value(start)).then_some(start)
            }
            ValueDef::Param(block, _) => (!self.members.contains(&block)).then_some(value),
            _ => None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan(
    func: &Function,
    cfg: &ControlFlowGraph,
    domtree: &DominatorTree,
    loops: &LoopAnalysis,
    lp: Loop,
    provenance: &Provenance,
    writable: u64,
) -> Option<Plan> {
    let header = loops.loop_header(lp);
    let blocks: Vec<Block> = func.layout.blocks().filter(|&block| loops.innermost_loop(block) == Some(lp)).collect();
    let members: HashSet<Block> = blocks.iter().copied().collect();
    let mut accesses: Vec<Inst> = Vec::new();
    for &block in &blocks {
        for inst in func.layout.block_insts(block) {
            let opcode = func.dfg.insts[inst].opcode();
            if opcode.is_call() || opcode.is_return() || opcode == Opcode::BrTable || opcode == Opcode::Fence {
                return None;
            }
            match func.dfg.insts[inst] {
                InstructionData::Load { .. } | InstructionData::Store { .. } => accesses.push(inst),
                _ if opcode.can_load() || opcode.can_store() => return None,
                _ => {}
            }
        }
    }
    let mut entering = Vec::new();
    let mut entering_args = Vec::new();
    let mut back_args = Vec::new();
    let mut preds: Vec<Block> = cfg.pred_iter(header).map(|pred| pred.block).collect();
    preds.sort();
    preds.dedup();
    for pred in preds {
        for (edge, args) in edges_into(func, pred, header) {
            if members.contains(&pred) {
                back_args.push(args);
            } else {
                entering.push(edge);
                entering_args.push(args);
            }
        }
    }
    let plain = |edge: &Edge| matches!(func.dfg.insts[edge.inst].opcode(), Opcode::Jump | Opcode::Brif);
    if entering.is_empty() || !entering.iter().all(plain) {
        return None;
    }
    let shape = Shape { header, members, entering_args, back_args };
    let mut held: Vec<Held> = Vec::new();
    for &inst in &accesses {
        let ty = match func.dfg.insts[inst] {
            InstructionData::Load { opcode: Opcode::Load, .. } => func.dfg.value_type(func.dfg.first_result(inst)),
            InstructionData::Store { opcode: Opcode::Store, args: [value, _], .. } => func.dfg.value_type(value),
            _ => continue,
        };
        let Some(address) = address_of(func, inst).and_then(|address| shape.invariant(func, address)) else { continue };
        if !slot_type(ty) {
            continue;
        }
        let place = Place { address, offset: immediate_offset(func, inst), ty };
        let stores = matches!(func.dfg.insts[inst], InstructionData::Store { .. });
        match held.iter_mut().find(|group| group.place == place) {
            Some(group) => {
                group.accesses.push(inst);
                group.stored |= stores;
            }
            None => held.push(Held {
                place,
                flags: func.dfg.insts[inst].memflags_data(&func.dfg).expect("a load or a store has memory flags"),
                accesses: vec![inst],
                stored: stores,
            }),
        }
    }
    held.retain(|group| holds(func, domtree, &shape, &accesses, group, provenance, writable));
    if held.is_empty() {
        return None;
    }
    let exits = blocks
        .iter()
        .filter_map(|&block| func.layout.last_inst(block))
        .flat_map(|last| {
            let pool = &func.dfg.value_lists;
            func.dfg.insts[last]
                .branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)
                .iter()
                .enumerate()
                .filter(|(_, call)| !shape.members.contains(&call.block(pool)))
                .map(move |(at, _)| Edge { inst: last, at })
                .collect::<Vec<_>>()
        })
        .collect();
    Some(Plan { entering, exits, held })
}

#[allow(clippy::too_many_arguments)]
fn holds(
    func: &Function,
    domtree: &DominatorTree,
    shape: &Shape,
    accesses: &[Inst],
    group: &Held,
    provenance: &Provenance,
    writable: u64,
) -> bool {
    let place = group.place;
    let mut bits = provenance.bits(place.address);
    if group.stored {
        bits &= writable;
    }
    let mut others = 0;
    let mut others_through_memory = false;
    for &inst in accesses.iter().filter(|inst| !group.accesses.contains(inst)) {
        let stores = matches!(func.dfg.insts[inst], InstructionData::Store { .. });
        if !group.stored && !stores {
            continue;
        }
        let address = address_of(func, inst).expect("an access has an address");
        let bytes = access_bytes(func, inst).expect("an access has a size");
        if shape.invariant(func, address) == Some(place.address) {
            if place.overlaps(immediate_offset(func, inst), bytes) {
                return false;
            }
        } else {
            others |= provenance.bits(address);
            others_through_memory |= provenance.loaded.contains(&address);
        }
    }
    bits &= !others;
    if others_through_memory {
        bits &= provenance.free;
    }
    if provenance.loaded.contains(&place.address) && others & !provenance.free != 0 {
        return false;
    }
    bits != 0 && reached_on_entry(func, domtree, shape, group)
}

fn reached_on_entry(func: &Function, domtree: &DominatorTree, shape: &Shape, group: &Held) -> bool {
    if group.accesses.iter().any(|&inst| func.layout.inst_block(inst) == Some(shape.header)) {
        return true;
    }
    let mut block = domtree.idom(shape.header);
    while let Some(dominator) = block {
        let covered = func.layout.block_insts(dominator).any(|inst| {
            address_of(func, inst) == Some(group.place.address)
                && access_bytes(func, inst).is_some_and(|bytes| group.place.covered_by(immediate_offset(func, inst), bytes))
        });
        if covered {
            return true;
        }
        block = domtree.idom(dominator);
    }
    false
}

fn split(func: &mut Function, edge: Edge) -> Block {
    let pool = &func.dfg.value_lists;
    let call = func.dfg.insts[edge.inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)[edge.at];
    let to = call.block(pool);
    let args: Vec<BlockArg> = call.args(pool).collect();
    let from = func.layout.inst_block(edge.inst).expect("a split edge leaves a block in the layout");
    let block = func.dfg.make_block();
    func.layout.insert_block_after(block, from);
    if func.layout.is_cold(to) {
        func.layout.set_cold(block);
    }
    FuncCursor::new(func).at_bottom(block).ins().jump(to, &args);
    let direct = func.dfg.block_call(block, &[]);
    match &mut func.dfg.insts[edge.inst] {
        InstructionData::Jump { destination, .. } => *destination = direct,
        InstructionData::Brif { blocks, .. } => blocks[edge.at] = direct,
        _ => unreachable!("only a jump or a brif edge is split"),
    }
    block
}

fn apply(func: &mut Function, plan: &Plan) {
    let slots: Vec<StackSlot> = plan
        .held
        .iter()
        .map(|group| {
            let bytes = group.place.ty.bytes();
            func.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, bytes, bytes.trailing_zeros() as u8))
        })
        .collect();
    for &edge in &plan.entering {
        let block = split(func, edge);
        let mut cursor = FuncCursor::new(func).at_first_insertion_point(block);
        for (group, &slot) in plan.held.iter().zip(&slots) {
            let place = group.place;
            let value = cursor.ins().load(place.ty, group.flags, place.address, place.offset as i32);
            stored(&mut cursor, value, slot);
        }
    }
    for &edge in &plan.exits {
        let block = split(func, edge);
        let mut cursor = FuncCursor::new(func).at_first_insertion_point(block);
        for (group, &slot) in plan.held.iter().zip(&slots).filter(|(group, _)| group.stored) {
            let place = group.place;
            let address = cursor.ins().stack_addr(types::I64, slot, 0);
            let value = cursor.ins().load(place.ty, MemFlagsData::trusted(), address, 0);
            cursor.ins().store(group.flags, value, place.address, place.offset as i32);
        }
    }
    for (group, &slot) in plan.held.iter().zip(&slots) {
        for &inst in &group.accesses {
            let address = FuncCursor::new(func).at_inst(inst).ins().stack_addr(types::I64, slot, 0);
            match func.dfg.insts[inst] {
                InstructionData::Load { .. } => {
                    func.replace(inst).load(group.place.ty, MemFlagsData::trusted(), address, 0);
                }
                InstructionData::Store { args: [value, _], .. } => {
                    func.replace(inst).store(MemFlagsData::trusted(), value, address, 0);
                }
                _ => unreachable!("only loads and stores are held"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::{NoAlias, hold_loop_memory};
    use crate::promote::promote_stack_slots;

    const CALLER: &str = "
function u0:1() -> i64 {
    ss0 = explicit_slot 32
    ss1 = explicit_slot 32
    fn0 = u0:0 (i64, i64) -> i64

block0:
    v8 = stack_addr.i64 ss0
    v9 = stack_addr.i64 ss1
    v0 = iconst.i64 0
    store v0, v8+0
    v1 = iconst.i64 20
    store v1, v8+8
    v2 = iconst.i64 30
    store v2, v8+16
    v3 = iconst.i64 40
    store v3, v8+24
    v4 = iconst.i64 1
    store v4, v9+0
    v5 = iconst.i64 2
    store v5, v9+8
    v6 = iconst.i64 3
    store v6, v9+16
    v7 = iconst.i64 4
    store v7, v9+24
    v10 = call fn0(v8, v9)
    return v10
}
";

    fn summed(read_from: &str) -> Function {
        let text = format!(
            "
function u0:0(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    store v2, v0
    v3 = iconst.i64 3
    jump block1(v3)

block1(v4: i64):
    v5 = icmp slt v4, v2
    brif v5, block3, block2

block2:
    v13 = iconst.i64 8
    v6 = imul v4, v13
    v7 = iadd {read_from}, v6
    v8 = load.i64 v7
    v9 = load.i64 v0
    v10 = iadd v9, v8
    store v10, v0
    v14 = iconst.i64 1
    v11 = isub v4, v14
    jump block1(v11)

block3:
    v12 = load.i64 v0
    return v12
}}
"
        );
        cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0)
    }

    fn answer(callee: &Function) -> i64 {
        let caller = cranelift_reader::parse_functions(CALLER).expect("the caller's CLIF parses").remove(0);
        let mut store = FunctionStore::default();
        store.add(caller.name.to_string(), &caller);
        store.add(callee.name.to_string(), callee);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name("u0:1", &[]).expect("the caller runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the caller returns"),
        }
    }

    fn accesses_in_the_loop(func: &Function) -> usize {
        func.layout
            .blocks()
            .filter(|block| matches!(block.as_u32(), 1 | 2))
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| {
                let opcode = func.dfg.insts[inst].opcode();
                opcode.can_load() || opcode.can_store()
            })
            .count()
    }

    fn held(read_from: &str) -> (usize, usize, i64) {
        let mut func = summed(read_from);
        let before = answer(&func);
        let count = hold_loop_memory(&mut func, &[NoAlias { param: 0, read_only: false }]);
        promote_stack_slots(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with held memory passes the verifier");
        assert_eq!(answer(&func), before, "holding memory in a register keeps the answer");
        (count, accesses_in_the_loop(&func), before)
    }

    fn copied(written_through: &str) -> (usize, usize, i64) {
        let callee = format!(
            "
function u0:2(i64, i64, i64) -> i64 {{
    fn0 = u0:9 (i64)

block0(v0: i64, v1: i64, v2: i64):
    call fn0(v0)
    v9 = load.i64 v1
    v13 = load.i64 v0+8
    v3 = iconst.i64 0
    jump block1(v3)

block1(v4: i64):
    v5 = icmp slt v4, v2
    brif v5, block2, block3

block2:
    v6 = load.i64 v0+8
    v10 = iconst.i64 8
    v7 = imul v4, v10
    v8 = iadd {written_through}, v7
    store v6, v8
    v11 = iconst.i64 1
    v12 = iadd v4, v11
    jump block1(v12)

block3:
    return v3
}}
"
        );
        let written = if written_through == "v1" { "v1" } else { "v2" };
        let caller = format!(
            "
function u0:1() -> i64 {{
    ss0 = explicit_slot 16
    ss1 = explicit_slot 32
    ss2 = explicit_slot 32
    fn0 = u0:2 (i64, i64, i64) -> i64

block0:
    v0 = stack_addr.i64 ss0
    v1 = stack_addr.i64 ss1
    v2 = stack_addr.i64 ss2
    v3 = iconst.i64 7
    store v3, v0+8
    store v2, v1
    v4 = iconst.i64 4
    v5 = call fn0(v0, v1, v4)
    v6 = load.i64 {written}+24
    return v6
}}

function u0:9(i64) {{
block0(v0: i64):
    return
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&callee).expect("the test's CLIF parses").remove(0);
        let functions = cranelift_reader::parse_functions(&caller).expect("the caller's CLIF parses");
        let run = |callee: &Function| {
            let mut store = FunctionStore::default();
            for function in functions.iter().chain([callee]) {
                store.add(function.name.to_string(), function);
            }
            let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
            match interpreter.call_by_name("u0:1", &[]).expect("the caller runs in the interpreter") {
                ControlFlow::Return(results) => match results[0] {
                    DataValue::I64(value) => value,
                    ref other => panic!("an i64 result, got {other:?}"),
                },
                _ => panic!("the caller returns"),
            }
        };
        let before = run(&func);
        let no_alias = [NoAlias { param: 0, read_only: true }, NoAlias { param: 1, read_only: false }];
        let count = hold_loop_memory(&mut func, &no_alias);
        promote_stack_slots(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with held memory passes the verifier");
        assert_eq!(run(&func), before, "holding memory in a register keeps the answer");
        (count, accesses_in_the_loop(&func), before)
    }

    fn pivot_held(pivot: &str) -> (usize, i64) {
        let callee = format!(
            "
function u0:2(i64, i64, i64) -> i64 {{
    fn0 = u0:9 (i64)
    fn1 = u0:10 (i64) -> i64

block0(v0: i64, v1: i64, v2: i64):
    call fn0(v0)
    call fn0(v1)
    v3 = iconst.i64 0
    v14 = call fn1(v3)
    v16 = call fn1(v0)
    {pivot}
    v13 = load.i64 v15
    jump block1(v3)

block1(v4: i64):
    v5 = icmp slt v4, v2
    brif v5, block2, block3

block2:
    v6 = load.i64 v15
    v10 = iconst.i64 8
    v7 = imul v4, v10
    v8 = iadd v1, v7
    store v6, v8
    v11 = iconst.i64 1
    v12 = iadd v4, v11
    jump block1(v12)

block3:
    return v3
}}
"
        );
        let caller = "
function u0:1() -> i64 {
    ss0 = explicit_slot 16
    ss1 = explicit_slot 32
    fn0 = u0:2 (i64, i64, i64) -> i64

block0:
    v0 = stack_addr.i64 ss0
    v1 = stack_addr.i64 ss1
    v3 = iconst.i64 7
    store v3, v0+8
    v4 = iconst.i64 4
    v5 = call fn0(v0, v1, v4)
    v6 = load.i64 v1+24
    return v6
}

function u0:9(i64) {
block0(v0: i64):
    return
}

function u0:10(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 8
    v2 = iadd v0, v1
    return v2
}
";
        let mut func = cranelift_reader::parse_functions(&callee).expect("the test's CLIF parses").remove(0);
        let functions = cranelift_reader::parse_functions(caller).expect("the caller's CLIF parses");
        let run = |callee: &Function| {
            let mut store = FunctionStore::default();
            for function in functions.iter().chain([callee]) {
                store.add(function.name.to_string(), function);
            }
            let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
            match interpreter.call_by_name("u0:1", &[]).expect("the caller runs in the interpreter") {
                ControlFlow::Return(results) => match results[0] {
                    DataValue::I64(value) => value,
                    ref other => panic!("an i64 result, got {other:?}"),
                },
                _ => panic!("the caller returns"),
            }
        };
        let before = run(&func);
        let no_alias = [NoAlias { param: 0, read_only: true }, NoAlias { param: 1, read_only: false }];
        let count = hold_loop_memory(&mut func, &no_alias);
        promote_stack_slots(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with held memory passes the verifier");
        assert_eq!(run(&func), before, "holding memory in a register keeps the answer");
        (count, before)
    }

    #[test]
    fn a_parameter_offset_by_a_number_from_a_call_is_still_the_parameter_and_a_pointer_that_may_come_from_a_call_is_not() {
        assert_eq!(pivot_held("v15 = iadd v0, v14"), (1, 7), "only the offset comes from a call, so the pivot is the parameter's");
        assert_eq!(
            pivot_held("v22 = select v2, v16, v0\n    v18 = isub v22, v0\n    v19 = iconst.i64 3\n    v20 = ushr v18, v19\n    v21 = ishl v20, v19\n    v15 = iadd v0, v21"),
            (1, 7),
            "an index measured from a returned pointer is a number, so the pivot is still the parameter's"
        );
        assert_eq!(
            pivot_held("v17 = select v2, v0, v16\n    v15 = iadd v17, v14"),
            (0, 7),
            "the pivot's pointer may be the call's, which may be the escaped scratch"
        );
    }

    #[test]
    fn a_value_read_through_a_pointer_that_escaped_is_held_while_the_loop_writes_through_parameters_and_not_through_a_pointer_from_memory() {
        assert_eq!(copied("v1"), (1, 1, 7), "the loop writes only through the other parameter, so the read leaves the loop");
        assert_eq!(copied("v9"), (0, 2, 7), "the loop writes through a pointer read from memory, which may be the escaped one");
    }

    #[test]
    fn a_sum_kept_behind_a_noalias_pointer_stays_in_a_register_through_its_loop_unless_the_loop_reads_through_that_pointer() {
        assert_eq!(held("v1"), (1, 1, 10), "the loop reads only the other pointer, so the sum stays in a register");
        assert_eq!(held("v0"), (0, 3, 180), "the loop reads the sum's own memory, so the sum stays in memory");
    }
}

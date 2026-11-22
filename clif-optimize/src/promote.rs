use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    Block, Function, Inst, InstBuilder, InstructionData, MemFlagsData, Opcode, StackSlot, Type, Value, types,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct Fragment {
    slot: StackSlot,
    offset: i64,
    width: i64,
}

#[derive(Clone, Copy, Debug)]
enum Access {
    Load(Value, Option<Opcode>),
    Store(Value, bool),
}

fn narrow_store(opcode: Opcode) -> Option<Type> {
    match opcode {
        Opcode::Istore8 => Some(types::I8),
        Opcode::Istore16 => Some(types::I16),
        Opcode::Istore32 => Some(types::I32),
        _ => None,
    }
}

fn extending_load(opcode: Opcode) -> Option<(Type, Opcode)> {
    match opcode {
        Opcode::Uload8 => Some((types::I8, Opcode::Uextend)),
        Opcode::Sload8 => Some((types::I8, Opcode::Sextend)),
        Opcode::Uload16 => Some((types::I16, Opcode::Uextend)),
        Opcode::Sload16 => Some((types::I16, Opcode::Sextend)),
        Opcode::Uload32 => Some((types::I32, Opcode::Uextend)),
        Opcode::Sload32 => Some((types::I32, Opcode::Sextend)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct Use {
    inst: Inst,
    offset: i64,
    ty: Type,
    access: Access,
}

impl Use {
    fn end(&self) -> i64 {
        self.offset + i64::from(self.ty.bytes())
    }
}

#[derive(Default)]
struct SlotUses {
    accesses: Vec<Use>,
    addresses: Vec<Inst>,
}

enum Frame {
    Enter(Block),
    Exit(Vec<Fragment>),
}

pub(crate) fn promote_stack_slots(func: &mut Function) -> usize {
    let mut promoted = 0;
    loop {
        match promote_round(func) {
            0 => return promoted,
            round => promoted += round,
        }
    }
}

fn promote_round(func: &mut Function) -> usize {
    if shares_branch_tables(func) {
        return 0;
    }
    func.dfg.resolve_all_aliases();
    drop_unreached(func);
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let Survey { uses, escaped, decided } = survey(func, &domtree);
    let settled = decided.len();
    for (inst, holds) in decided {
        func.stencil.replace(inst).iconst(types::I8, i64::from(holds));
    }
    let fragments = fragments(func, &uses, &escaped);
    if fragments.is_empty() {
        return settled;
    }
    let promoted: BTreeSet<StackSlot> = fragments.keys().map(|fragment| fragment.slot).collect();
    rewrite(func, &cfg, &domtree, &uses, &fragments, &promoted);
    for &slot in &promoted {
        func.sized_stack_slots[slot].size = 0;
    }
    promoted.len() + settled
}

struct Survey {
    uses: BTreeMap<StackSlot, SlotUses>,
    escaped: HashSet<StackSlot>,
    decided: Vec<(Inst, bool)>,
}

fn same_place(func: &Function, a: Option<&(StackSlot, i64)>, b: Option<&(StackSlot, i64)>, b_constant: Option<&i64>) -> Option<bool> {
    let &(slot, offset) = a?;
    let inside = |offset: i64| (0..i64::from(func.sized_stack_slots[slot].size)).contains(&offset);
    match (b, b_constant) {
        (Some(&(other, other_offset)), _) if other == slot && inside(offset) && inside(other_offset) => Some(offset == other_offset),
        (None, Some(0)) if inside(offset) => Some(false),
        _ => None,
    }
}

fn settled_compare(func: &Function, cond: IntCC, a: (Option<&(StackSlot, i64)>, Option<&i64>), b: (Option<&(StackSlot, i64)>, Option<&i64>)) -> Option<bool> {
    let equal = same_place(func, a.0, b.0, b.1).or_else(|| same_place(func, b.0, a.0, a.1))?;
    match cond {
        IntCC::Equal => Some(equal),
        IntCC::NotEqual => Some(!equal),
        _ => None,
    }
}

fn drop_unreached(func: &mut Function) {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let unreached: Vec<Block> = func.layout.blocks().filter(|&block| !domtree.is_reachable(block)).collect();
    for block in unreached {
        while let Some(inst) = func.layout.first_inst(block) {
            func.layout.remove_inst(inst);
        }
        func.layout.remove_block(block);
    }
}

fn shares_branch_tables(func: &Function) -> bool {
    let mut jump_tables = HashSet::new();
    let mut exception_tables = HashSet::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            match func.dfg.insts[inst] {
                InstructionData::BranchTable { table, .. } if !jump_tables.insert(table) => return true,
                InstructionData::TryCall { exception, .. } | InstructionData::TryCallIndirect { exception, .. }
                    if !exception_tables.insert(exception) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

fn survey(func: &Function, domtree: &DominatorTree) -> Survey {
    let mut address: HashMap<Value, (StackSlot, i64)> = HashMap::new();
    let mut constant: HashMap<Value, i64> = HashMap::new();
    let mut uses: BTreeMap<StackSlot, SlotUses> = BTreeMap::new();
    let mut escaped: HashSet<StackSlot> = HashSet::new();
    let mut decided: Vec<(Inst, bool)> = Vec::new();
    let reachable: Vec<Block> = domtree.cfg_rpo().copied().collect();
    for &block in &reachable {
        for inst in func.layout.block_insts(block) {
            match func.dfg.insts[inst] {
                InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => {
                    let result = func.dfg.first_result(inst);
                    let width = func.dfg.value_type(result).bits();
                    constant.insert(result, imm.sign_extend_from_width(width).bits());
                }
                InstructionData::StackAddr { opcode: Opcode::StackAddr, stack_slot, offset } => {
                    address.insert(func.dfg.first_result(inst), (stack_slot, i64::from(offset)));
                    uses.entry(stack_slot).or_default().addresses.push(inst);
                }
                InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] }
                    if address.contains_key(&a) != address.contains_key(&b) =>
                {
                    let (base, other) = if address.contains_key(&a) { (a, b) } else { (b, a) };
                    let (slot, offset) = address[&base];
                    match constant.get(&other) {
                        Some(&step) => {
                            address.insert(func.dfg.first_result(inst), (slot, offset + step));
                            uses.entry(slot).or_default().addresses.push(inst);
                        }
                        None => {
                            escaped.insert(slot);
                        }
                    }
                }
                InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond }
                    if address.contains_key(&a) || address.contains_key(&b) =>
                {
                    let a_is = (address.get(&a), constant.get(&a));
                    let b_is = (address.get(&b), constant.get(&b));
                    match settled_compare(func, cond, a_is, b_is) {
                        Some(holds) => decided.push((inst, holds)),
                        None => escaped.extend([a_is.0, b_is.0].into_iter().flatten().map(|&(slot, _)| slot)),
                    }
                }
                InstructionData::Load { opcode, arg, flags, offset }
                    if address.contains_key(&arg) && (opcode == Opcode::Load || extending_load(opcode).is_some()) =>
                {
                    let (slot, base) = address[&arg];
                    if func.dfg.mem_flags[flags].explicit_endianness().is_some() {
                        escaped.insert(slot);
                        continue;
                    }
                    let result = func.dfg.first_result(inst);
                    let (ty, extend) = match extending_load(opcode) {
                        Some((narrow, extend)) => (narrow, Some(extend)),
                        None => (func.dfg.value_type(result), None),
                    };
                    uses.entry(slot).or_default().accesses.push(Use {
                        inst,
                        offset: base + i64::from(offset),
                        ty,
                        access: Access::Load(result, extend),
                    });
                }
                InstructionData::Store { opcode, args: [value, addr], flags, offset }
                    if address.contains_key(&addr) && (opcode == Opcode::Store || narrow_store(opcode).is_some()) =>
                {
                    let (slot, base) = address[&addr];
                    if let Some(&(stored, _)) = address.get(&value) {
                        escaped.insert(stored);
                    }
                    if func.dfg.mem_flags[flags].explicit_endianness().is_some() {
                        escaped.insert(slot);
                        continue;
                    }
                    uses.entry(slot).or_default().accesses.push(Use {
                        inst,
                        offset: base + i64::from(offset),
                        ty: narrow_store(opcode).unwrap_or(func.dfg.value_type(value)),
                        access: Access::Store(value, narrow_store(opcode).is_some()),
                    });
                }
                _ => {
                    for value in func.dfg.inst_values(inst) {
                        if let Some(&(slot, _)) = address.get(&value) {
                            escaped.insert(slot);
                        }
                    }
                }
            }
        }
    }
    let reached: HashSet<Block> = reachable.into_iter().collect();
    for block in func.layout.blocks().filter(|block| !reached.contains(block)) {
        for inst in func.layout.block_insts(block) {
            if let InstructionData::StackAddr { stack_slot, .. } = func.dfg.insts[inst] {
                escaped.insert(stack_slot);
            }
            for value in func.dfg.inst_values(inst) {
                if let Some(&(slot, _)) = address.get(&value) {
                    escaped.insert(slot);
                }
            }
        }
    }
    Survey { uses, escaped, decided }
}

fn supported(ty: Type) -> bool {
    matches!(ty, types::I8 | types::I16 | types::I32 | types::I64 | types::I128 | types::F32 | types::F64)
}

fn container(width: i64) -> Type {
    match width {
        1 => types::I8,
        2 => types::I16,
        3..=4 => types::I32,
        5..=8 => types::I64,
        _ => types::I128,
    }
}

fn fragments(
    func: &Function,
    uses: &BTreeMap<StackSlot, SlotUses>,
    escaped: &HashSet<StackSlot>,
) -> BTreeMap<Fragment, Type> {
    let mut fragments = BTreeMap::new();
    for (&slot, slot_uses) in uses {
        let accesses = &slot_uses.accesses;
        if escaped.contains(&slot) || accesses.is_empty() {
            continue;
        }
        let size = i64::from(func.sized_stack_slots[slot].size);
        if accesses.iter().any(|access| !supported(access.ty) || access.offset < 0 || access.offset >= size) {
            continue;
        }
        let bounds: BTreeSet<i64> = accesses.iter().flat_map(|access| [access.offset, access.end()]).collect();
        let bounds: Vec<i64> = bounds.into_iter().collect();
        for pair in bounds.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            let covering: Vec<&Use> =
                accesses.iter().filter(|access| access.offset <= start && end <= access.end()).collect();
            let Some(first) = covering.first() else { continue };
            let exact = covering
                .iter()
                .all(|access| access.offset == start && access.end() == end && access.ty == first.ty);
            let ty = if exact { first.ty } else { container(end - start) };
            fragments.insert(Fragment { slot, offset: start, width: end - start }, ty);
        }
    }
    fragments
}

fn dominance_frontier(cfg: &ControlFlowGraph, domtree: &DominatorTree) -> HashMap<Block, HashSet<Block>> {
    let mut frontier: HashMap<Block, HashSet<Block>> = HashMap::new();
    for &block in domtree.cfg_rpo() {
        let preds: HashSet<Block> =
            cfg.pred_iter(block).map(|pred| pred.block).filter(|pred| domtree.is_reachable(*pred)).collect();
        if preds.len() < 2 {
            continue;
        }
        let idom = domtree.idom(block);
        for pred in preds {
            let mut runner = Some(pred);
            while let Some(current) = runner {
                if Some(current) == idom {
                    break;
                }
                frontier.entry(current).or_default().insert(block);
                runner = domtree.idom(current);
            }
        }
    }
    frontier
}

fn zeros(func: &mut Function, fragments: &BTreeMap<Fragment, Type>) -> HashMap<Type, Value> {
    let entry = func.layout.entry_block().expect("a function with a stack slot access has an entry block");
    let mut cursor = FuncCursor::new(func).at_first_insertion_point(entry);
    let mut zeros = HashMap::new();
    for &ty in fragments.values() {
        if zeros.contains_key(&ty) {
            continue;
        }
        let zero = match ty {
            types::I128 => {
                let low = cursor.ins().iconst(types::I64, 0);
                cursor.ins().uextend(types::I128, low)
            }
            types::F32 => cursor.ins().f32const(0.0f32),
            types::F64 => cursor.ins().f64const(0.0f64),
            _ => cursor.ins().iconst(ty, 0),
        };
        zeros.insert(ty, zero);
    }
    zeros
}

fn bits_of(ty: Type) -> Type {
    match ty {
        types::F32 => types::I32,
        types::F64 => types::I64,
        _ => ty,
    }
}

fn shifted_left(cursor: &mut FuncCursor<'_>, value: Value, bits: i64) -> Value {
    if bits == 0 {
        return value;
    }
    let amount = cursor.ins().iconst(types::I64, bits);
    cursor.ins().ishl(value, amount)
}

fn shifted_right(cursor: &mut FuncCursor<'_>, value: Value, bits: i64) -> Value {
    if bits == 0 {
        return value;
    }
    let amount = cursor.ins().iconst(types::I64, bits);
    cursor.ins().ushr(value, amount)
}

fn split(func: &mut Function, access: &Use, value: Value, covered: &[(Fragment, Type)]) -> Vec<Value> {
    if let [(_, ty)] = covered
        && *ty == access.ty
    {
        return vec![value];
    }
    let mut cursor = FuncCursor::new(func).at_inst(access.inst);
    let bits = match access.ty {
        types::F32 | types::F64 => cursor.ins().bitcast(bits_of(access.ty), MemFlagsData::new(), value),
        _ => value,
    };
    covered
        .iter()
        .map(|&(fragment, ty)| {
            let moved = shifted_right(&mut cursor, bits, 8 * (fragment.offset - access.offset));
            let narrow = if ty.bits() < bits_of(access.ty).bits() { cursor.ins().ireduce(ty, moved) } else { moved };
            let spare = i64::from(ty.bits()) - 8 * fragment.width;
            let raised = shifted_left(&mut cursor, narrow, spare);
            shifted_right(&mut cursor, raised, spare)
        })
        .collect()
}

fn join(func: &mut Function, access: &Use, values: &[Value], covered: &[(Fragment, Type)]) -> Value {
    if let [(_, ty)] = covered
        && *ty == access.ty
    {
        return values[0];
    }
    let mut cursor = FuncCursor::new(func).at_inst(access.inst);
    let bits = bits_of(access.ty);
    let mut joined: Option<Value> = None;
    for (&(fragment, ty), &value) in covered.iter().zip(values) {
        let wide = if ty.bits() < bits.bits() { cursor.ins().uextend(bits, value) } else { value };
        let placed = shifted_left(&mut cursor, wide, 8 * (fragment.offset - access.offset));
        joined = Some(match joined {
            Some(sum) => cursor.ins().bor(sum, placed),
            None => placed,
        });
    }
    let joined = joined.expect("a load covers at least one fragment");
    match access.ty {
        types::F32 | types::F64 => cursor.ins().bitcast(access.ty, MemFlagsData::new(), joined),
        _ => joined,
    }
}

fn rewrite(
    func: &mut Function,
    cfg: &ControlFlowGraph,
    domtree: &DominatorTree,
    uses: &BTreeMap<StackSlot, SlotUses>,
    fragments: &BTreeMap<Fragment, Type>,
    promoted: &BTreeSet<StackSlot>,
) {
    let mut access_of: HashMap<Inst, Use> = HashMap::new();
    let mut covers: HashMap<Inst, Vec<(Fragment, Type)>> = HashMap::new();
    for &slot in promoted {
        for access in &uses[&slot].accesses {
            access_of.insert(access.inst, *access);
            let start = Fragment { slot, offset: access.offset, width: 0 };
            let end = Fragment { slot, offset: access.end(), width: 0 };
            covers.insert(access.inst, fragments.range(start..end).map(|(&fragment, &ty)| (fragment, ty)).collect());
        }
    }

    let mut stores_in: HashMap<Fragment, HashSet<Block>> = HashMap::new();
    let mut exposed: HashMap<Fragment, HashSet<Block>> = HashMap::new();
    for &block in domtree.cfg_rpo() {
        let mut stored: HashSet<Fragment> = HashSet::new();
        for inst in func.layout.block_insts(block) {
            let Some(access) = access_of.get(&inst) else { continue };
            for &(fragment, _) in &covers[&inst] {
                match access.access {
                    Access::Store(..) => {
                        stores_in.entry(fragment).or_default().insert(block);
                        stored.insert(fragment);
                    }
                    Access::Load(..) if !stored.contains(&fragment) => {
                        exposed.entry(fragment).or_default().insert(block);
                    }
                    Access::Load(..) => {}
                }
            }
        }
    }

    let mut live_in: HashMap<Fragment, HashSet<Block>> = HashMap::new();
    for (&fragment, blocks) in &exposed {
        let live = live_in.entry(fragment).or_default();
        let mut work: Vec<Block> = blocks.iter().copied().collect();
        live.extend(blocks.iter().copied());
        let kills = stores_in.get(&fragment);
        while let Some(block) = work.pop() {
            for pred in cfg.pred_iter(block) {
                let pred = pred.block;
                if !domtree.is_reachable(pred) || kills.is_some_and(|kills| kills.contains(&pred)) {
                    continue;
                }
                if live.insert(pred) {
                    work.push(pred);
                }
            }
        }
    }

    let frontier = dominance_frontier(cfg, domtree);
    let mut phis: BTreeMap<Block, Vec<Fragment>> = BTreeMap::new();
    for &fragment in fragments.keys() {
        let Some(defs) = stores_in.get(&fragment) else { continue };
        let Some(live) = live_in.get(&fragment) else { continue };
        let mut placed: HashSet<Block> = HashSet::new();
        let mut work: Vec<Block> = defs.iter().copied().collect();
        while let Some(block) = work.pop() {
            let Some(targets) = frontier.get(&block) else { continue };
            for &target in targets {
                if !placed.insert(target) {
                    continue;
                }
                if live.contains(&target) {
                    phis.entry(target).or_default().push(fragment);
                }
                if !defs.contains(&target) {
                    work.push(target);
                }
            }
        }
    }

    let zeros = zeros(func, fragments);
    let mut phi_values: HashMap<(Block, Fragment), Value> = HashMap::new();
    for (&block, block_fragments) in &phis {
        for &fragment in block_fragments {
            let param = func.dfg.append_block_param(block, fragments[&fragment]);
            phi_values.insert((block, fragment), param);
        }
    }

    let mut children: HashMap<Block, Vec<Block>> = HashMap::new();
    for &block in domtree.cfg_rpo() {
        if let Some(idom) = domtree.idom(block) {
            children.entry(idom).or_default().push(block);
        }
    }

    let mut stacks: HashMap<Fragment, Vec<Value>> = HashMap::new();
    let current = |stacks: &HashMap<Fragment, Vec<Value>>, fragment: &Fragment| -> Value {
        stacks.get(fragment).and_then(|stack| stack.last().copied()).unwrap_or(zeros[&fragments[fragment]])
    };
    let mut removed: Vec<Inst> = Vec::new();
    let entry = func.layout.entry_block().expect("a function with a stack slot access has an entry block");
    let mut work = vec![Frame::Enter(entry)];
    while let Some(frame) = work.pop() {
        let block = match frame {
            Frame::Exit(pushed) => {
                for fragment in pushed {
                    stacks.get_mut(&fragment).expect("a pushed fragment has a stack").pop();
                }
                continue;
            }
            Frame::Enter(block) => block,
        };
        let mut pushed = Vec::new();
        for &fragment in phis.get(&block).into_iter().flatten() {
            stacks.entry(fragment).or_default().push(phi_values[&(block, fragment)]);
            pushed.push(fragment);
        }
        let insts: Vec<Inst> = func.layout.block_insts(block).collect();
        for inst in insts {
            let Some(access) = access_of.get(&inst) else { continue };
            let covered = &covers[&inst];
            match access.access {
                Access::Store(value, narrowed) => {
                    let value = func.dfg.resolve_aliases(value);
                    let value = match narrowed {
                        true => FuncCursor::new(func).at_inst(inst).ins().ireduce(access.ty, value),
                        false => value,
                    };
                    let pieces = split(func, access, value, covered);
                    for (&(fragment, _), piece) in covered.iter().zip(pieces) {
                        stacks.entry(fragment).or_default().push(piece);
                        pushed.push(fragment);
                    }
                }
                Access::Load(result, extend) => {
                    let values: Vec<Value> = covered.iter().map(|(fragment, _)| current(&stacks, fragment)).collect();
                    let value = join(func, access, &values, covered);
                    let wide = func.dfg.value_type(result);
                    let value = match extend {
                        Some(Opcode::Sextend) => FuncCursor::new(func).at_inst(inst).ins().sextend(wide, value),
                        Some(_) => FuncCursor::new(func).at_inst(inst).ins().uextend(wide, value),
                        None => value,
                    };
                    func.dfg.detach_inst_results(inst);
                    func.dfg.change_to_alias(result, value);
                }
            }
            removed.push(inst);
        }
        if let Some(terminator) = func.layout.last_inst(block) {
            let dfg = &mut func.dfg;
            let pool = &mut dfg.value_lists;
            for call in dfg.insts[terminator].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables) {
                let Some(fragments) = phis.get(&call.block(pool)) else { continue };
                *call = call.deep_clone(pool);
                for fragment in fragments {
                    call.append_argument(current(&stacks, fragment), pool);
                }
            }
        }
        work.push(Frame::Exit(pushed));
        for &child in children.get(&block).into_iter().flatten() {
            work.push(Frame::Enter(child));
        }
    }

    for inst in removed {
        func.layout.remove_inst(inst);
    }
    for slot in promoted {
        for &inst in uses[slot].addresses.iter().rev() {
            func.layout.remove_inst(inst);
        }
    }
}

fn stored_narrow_then_read(read: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\n    ss0 = explicit_slot 8\nblock0(v0: i64):\n    v1 = stack_addr.i64 ss0\n    istore32 notrap aligned v0, v1\n    v2 = {read} notrap aligned v1\n    return v2\n}}\n"
    )
}

fn defined_by(func: &Function, value: Value) -> Option<(Opcode, Value)> {
    let def = func.dfg.value_def(func.dfg.resolve_aliases(value)).inst()?;
    let arg = *func.dfg.inst_args(def).first()?;
    Some((func.dfg.insts[def].opcode(), func.dfg.resolve_aliases(arg)))
}

fn read_back_as_its_low_half_extended(read: &str, what: &str) -> Result<(), String> {
    let text = stored_narrow_then_read(read);
    let mut func = cranelift_reader::parse_functions(&text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    promote_stack_slots(&mut func);
    let entry = func.layout.entry_block().ok_or("the function has an entry block")?;
    let ret = func.layout.last_inst(entry).ok_or("the entry block returns")?;
    let returned = func.dfg.inst_args(ret)[0];
    let param = func.dfg.block_params(entry)[0];
    let chain = defined_by(&func, returned).and_then(|(outer, inner)| Some((outer, defined_by(&func, inner)?)));
    let wanted = Some((Opcode::Sextend, (Opcode::Ireduce, param)));
    match chain == wanted {
        true => Ok(()),
        false => Err(format!("{what}: got {chain:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(promote_stack_slots)]
fn a_slot_stored_narrow_and_read_back_extended_becomes_its_value_narrowed_and_extended() -> Result<(), String> {
    read_back_as_its_low_half_extended("sload32.i64", "istore32 then sload32 of the same bytes")
}

#[sapling::breaks(a_slot_stored_narrow_and_read_back_extended_becomes_its_value_narrowed_and_extended)]
fn a_read_wider_than_the_narrow_store_takes_bytes_it_never_wrote() -> Result<(), String> {
    read_back_as_its_low_half_extended("load.i64", "istore32 then an eight-byte load of the same place")
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{Function, Inst, Opcode};
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::promote_stack_slots;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn parsed(text: &str) -> Vec<Function> {
        cranelift_reader::parse_functions(text).expect("the test's CLIF parses")
    }

    fn named<'a>(functions: &'a [Function], name: &str) -> &'a Function {
        functions.iter().find(|func| func.name.to_string() == name).expect("the named function")
    }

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

    fn run(functions: &[Function], name: &str, args: &[i64]) -> Vec<i64> {
        let mut store = FunctionStore::default();
        for func in functions {
            store.add(func.name.to_string(), func);
        }
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        let args: Vec<DataValue> = args.iter().map(|&arg| DataValue::I64(arg)).collect();
        match interpreter.call_by_name(name, &args).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => results
                .iter()
                .map(|result| match result {
                    DataValue::I64(value) => *value,
                    other => panic!("an i64 result, got {other:?}"),
                })
                .collect(),
            _ => panic!("the function returns"),
        }
    }

    fn promoted(functions: &mut [Function], name: &str) -> usize {
        let func = functions.iter_mut().find(|func| func.name.to_string() == name).expect("the named function");
        let count = promote_stack_slots(func);
        cranelift_codegen::verify_function(func, &settings::Flags::new(settings::builder()))
            .expect("the promoted function passes the verifier");
        count
    }

    const UNREACHED: &str = "
function %unreached(i64, i64) -> i64 {
    ss0 = explicit_slot 8

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    store notrap v0, v2
    brif v1, block1, block2

block1:
    v3 = iconst.i64 5
    store notrap v3, v2
    jump block3

block2:
    jump block3

block4:
    jump block3

block3:
    v4 = load.i64 notrap v2
    return v4
}
";

    #[test]
    fn a_slot_promoted_into_a_block_that_an_unreached_block_jumps_to_leaves_the_unreached_block_out() -> Result<(), String> {
        let mut functions = parsed(UNREACHED);
        let slots = promoted(&mut functions, "%unreached");
        is(
            (slots, run(&functions, "%unreached", &[7, 1]), run(&functions, "%unreached", &[7, 0])),
            (1, vec![5], vec![7]),
            "the slot promoted past a block nothing reaches",
        )
    }

    const FIELDS: &str = "
function %sum(i64, i64) -> i64 {
    ss0 = explicit_slot 16

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    v8 -> v2
    v3 = iconst.i64 8
    v4 = iadd v2, v3
    store notrap v0, v2
    store notrap v1, v4
    v5 = load.i64 notrap v8
    v6 = load.i64 notrap v4
    v7 = iadd v5, v6
    return v7
}

function %write(i64) {
block0(v0: i64):
    v1 = iconst.i64 7
    store notrap v1, v0
    return
}

function %escapes(i64) -> i64 {
    ss0 = explicit_slot 8
    sig0 = (i64)
    fn0 = %write sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    call fn0(v1)
    v2 = load.i64 notrap v1
    return v2
}
";

    #[test]
    fn a_slot_only_loaded_and_stored_becomes_values() {
        let mut functions = parsed(FIELDS);
        let slots = promoted(&mut functions, "%sum");
        let sum = named(&functions, "%sum");
        is(
            (slots, memory_ops(sum), slot_bytes(sum), run(&functions, "%sum", &[3, 4])),
            (1, 0, 0, vec![7]),
            "the two-field slot after promotion",
        )
        .expect("both fields, one through a constant offset and one read through an alias, become values, the slot takes no frame space, and the sum is unchanged");

        let slots = promoted(&mut functions, "%escapes");
        let escapes = named(&functions, "%escapes");
        is(
            (slots, memory_ops(escapes), slot_bytes(escapes), run(&functions, "%escapes", &[1])),
            (0, 3, 8, vec![7]),
            "a slot whose address reaches a call",
        )
        .expect("a slot the callee writes through stays in memory with its eight bytes, and the callee's write is seen");
    }

    const LOOP: &str = "
function %count(i64) -> i64 {
    ss0 = explicit_slot 8

block0(v0: i64):
    v1 = iconst.i64 0
    v2 = stack_addr.i64 ss0
    store notrap v1, v2
    jump block1(v0)

block1(v3: i64):
    v4 = load.i64 notrap v2
    v5 = iconst.i64 2
    v6 = iadd v4, v5
    store notrap v6, v2
    v7 = iconst.i64 1
    v8 = isub v3, v7
    brif v8, block1(v8), block2

block2:
    v9 = load.i64 notrap v2
    return v9
}

function %overwrite(i64) -> i64 {
    ss0 = explicit_slot 8

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    jump block1(v0)

block1(v2: i64):
    store notrap v2, v1
    v3 = load.i64 notrap v1
    v4 = iconst.i64 1
    v5 = isub v3, v4
    brif v5, block1(v5), block2

block2:
    v6 = load.i64 notrap v1
    return v6
}
";

    fn loop_head_after_promotion(functions: &mut [Function], name: &str) -> (usize, usize, usize, Vec<Vec<i64>>) {
        let before: Vec<Vec<i64>> = [1, 5, 9].iter().map(|&n| run(functions, name, &[n])).collect();
        let slots = promoted(functions, name);
        let func = named(functions, name);
        let head = func.layout.blocks().nth(1).expect("the loop head");
        let after: Vec<Vec<i64>> = [1, 5, 9].iter().map(|&n| run(functions, name, &[n])).collect();
        is(after.clone(), before, "every result of the loop").expect("promotion leaves every result unchanged");
        (slots, memory_ops(func), func.dfg.num_block_params(head), after)
    }

    #[test]
    fn a_field_stored_in_a_loop_meets_itself_at_the_loop_head() {
        let mut functions = parsed(LOOP);
        is(loop_head_after_promotion(&mut functions, "%count"), (1, 0, 2, vec![vec![2], vec![10], vec![18]]), "the loop's slot after promotion")
            .expect("the field carried around the loop becomes a loop-head parameter");

        is(loop_head_after_promotion(&mut functions, "%overwrite"), (1, 0, 1, vec![vec![1], vec![1], vec![1]]), "a loop that stores before it reads")
            .expect("a field stored before any read in the loop is not live at its head, so the head takes no parameter for it");
    }

    const MIXED: &str = "
function %tagged(i64, i64, i64) -> i64, i64 {
    ss0 = explicit_slot 8

block0(v0: i64, v1: i64, v2: i64):
    v3 = stack_addr.i64 ss0
    store notrap v0, v3
    v4 = ireduce.i32 v1
    store notrap v4, v3+4
    v5 = ireduce.i8 v2
    store notrap v5, v3
    v6 = load.i64 notrap v3
    v7 = load.i32 notrap v3
    v8 = uextend.i64 v7
    return v6, v8
}

function %big(i64, i64, i64) -> i64, i64 {
    ss0 = explicit_slot 8

block0(v0: i64, v1: i64, v2: i64):
    v3 = stack_addr.i64 ss0
    store notrap v0, v3
    v4 = ireduce.i32 v1
    store notrap v4, v3+4
    v5 = ireduce.i8 v2
    store notrap v5, v3
    v6 = load.i64 notrap big v3
    v7 = load.i32 notrap v3
    v8 = uextend.i64 v7
    return v6, v8
}
";

    #[test]
    fn bytes_written_at_one_width_are_read_back_at_another() {
        let args = [0x0102_0304_0506_0708, 0x1020_3040, 0xff];
        let mut functions = parsed(MIXED);
        let slots = promoted(&mut functions, "%tagged");
        let tagged = named(&functions, "%tagged");
        is(
            (slots, memory_ops(tagged), run(&functions, "%tagged", &args)),
            (1, 0, vec![0x1020_3040_0506_07ff, 0x0506_07ff]),
            "a word overwritten in its high half and its low byte, read back whole and as its low half",
        )
        .expect("each read joins the bytes the latest writes left, and the word's fifth byte does not leak into the bytes between the tag and the high half");

        let slots = promoted(&mut functions, "%big");
        let big = named(&functions, "%big");
        is(
            (slots, memory_ops(big), run(&functions, "%big", &args)),
            (0, 6, vec![0xff07_0605_4030_2010_u64 as i64, 0x0506_07ff]),
            "the same slot read once in big-endian order",
        )
        .expect("a read with its own byte order keeps the slot in memory, and it reads the bytes in that order");
    }

    const SHORT: &str = "
function %short(i64, i64) -> i64 {
    ss0 = explicit_slot 3

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    v3 = ireduce.i16 v1
    store notrap v3, v2+1
    v4 = ireduce.i8 v0
    store notrap v4, v2
    v5 = load.i32 notrap v2
    v6 = uextend.i64 v5
    return v6
}

function %outside(i64, i64) -> i64 {
    ss0 = explicit_slot 3

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    v3 = ireduce.i16 v1
    store notrap v3, v2+1
    v4 = load.i8 notrap v2+3
    v5 = uextend.i64 v4
    return v5
}
";

    #[test]
    fn a_read_that_runs_past_the_slot_reads_zero_there() {
        let mut functions = parsed(SHORT);
        let slots = promoted(&mut functions, "%short");
        let short = named(&functions, "%short");
        is((slots, memory_ops(short), run(&functions, "%short", &[0xab, 0x1234])), (1, 0, vec![0x0012_34ab]), "a three-byte slot read as four bytes")
            .expect("the tag and the payload become values, and the byte past the slot's end reads as zero");

        let slots = promoted(&mut functions, "%outside");
        let outside = named(&functions, "%outside");
        is((slots, memory_ops(outside)), (0, 3), "a three-byte slot read at its fourth byte")
            .expect("a read that starts past the slot's end keeps the slot in memory");
    }

    const NESTED: &str = "
function %write(i64) {
block0(v0: i64):
    v1 = iconst.i64 7
    store notrap v1, v0
    return
}

function %held(i64) -> i64 {
    ss0 = explicit_slot 8
    ss1 = explicit_slot 8

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    v2 = stack_addr.i64 ss1
    store notrap v1, v2
    v3 = load.i64 notrap v2
    v4 = load.i64 notrap v3
    return v4
}

function %held_escapes(i64) -> i64 {
    ss0 = explicit_slot 8
    ss1 = explicit_slot 8
    sig0 = (i64)
    fn0 = %write sig0

block0(v0: i64):
    v1 = stack_addr.i64 ss0
    store notrap v0, v1
    v2 = stack_addr.i64 ss1
    store notrap v1, v2
    v3 = load.i64 notrap v2
    call fn0(v3)
    v4 = load.i64 notrap v3
    return v4
}
";

    #[test]
    fn a_slot_whose_address_another_slot_held_goes_in_the_same_call() {
        let mut functions = parsed(NESTED);
        let slots = promoted(&mut functions, "%held");
        let held = named(&functions, "%held");
        is((slots, memory_ops(held), slot_bytes(held), run(&functions, "%held", &[3])), (2, 0, 0, vec![3]), "a value read through an address kept in another slot")
            .expect("once the slot holding the address becomes a value, the slot it points at is only loaded and stored, and goes too");

        let slots = promoted(&mut functions, "%held_escapes");
        let escapes = named(&functions, "%held_escapes");
        is((slots, memory_ops(escapes), run(&functions, "%held_escapes", &[3])), (1, 3, vec![7]), "the same pair when the address read back reaches a call")
            .expect("the slot holding the address goes, and the slot the call writes through stays in memory");
    }

    const CARRIED: &str = "
function %carried(i64, i64) -> i64 {
    ss0 = explicit_slot 8

block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = stack_addr.i64 ss0
    store notrap v2, v3
    jump block1(v0, v1)

block1(v4: i64, v5: i64):
    v6 = load.i64 notrap v3
    v7 = iadd v6, v5
    store notrap v7, v3
    v8 = iconst.i64 1
    v9 = isub v4, v8
    brif v9, block1(v9, v5), block2

block2:
    v10 = load.i64 notrap v3
    return v10
}
";

    fn destination(func: &Function, inst: Inst) -> (String, Vec<String>) {
        let call = func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)[0];
        let pool = &func.dfg.value_lists;
        (call.block(pool).to_string(), call.args(pool).filter_map(|arg| arg.as_value()).map(|value| value.to_string()).collect())
    }

    fn shares_its_list(func: &Function, live: Inst, dead: Inst) -> bool {
        let first_call = |inst: Inst| func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables)[0];
        first_call(live) == first_call(dead)
    }

    #[test]
    fn a_branch_given_new_arguments_leaves_a_dead_copy_of_it_its_old_ones() {
        let mut functions = parsed(CARRIED);
        let before = run(&functions, "%carried", &[4, 3]);
        let func = functions.iter_mut().find(|func| func.name.to_string() == "%carried").expect("the named function");
        let entry = func.layout.entry_block().expect("the entry block");
        let jump = func.layout.last_inst(entry).expect("the entry block's jump");
        let data = func.dfg.insts[jump];
        let copy = func.dfg.make_inst(data);
        let shared_before = shares_its_list(func, jump, copy);
        let slots = promoted(&mut functions, "%carried");
        let func = functions.iter_mut().find(|func| func.name.to_string() == "%carried").expect("the named function");
        let shared_after = shares_its_list(func, jump, copy);
        func.dfg.resolve_all_aliases();
        is(
            (shared_before, shared_after, slots, destination(func, jump), destination(func, copy)),
            (
                true,
                false,
                1,
                ("block1".to_string(), vec!["v0".to_string(), "v1".to_string(), "v2".to_string()]),
                ("block1".to_string(), vec!["v0".to_string(), "v1".to_string()]),
            ),
            "the entry jump and a dead copy of it that shared its arguments, as Cranelift's optimizer leaves one",
        )
        .expect("promotion gives the jump a list of its own before adding the slot's value, so the dead copy still reads its own two arguments and alias resolution walks it");
        is((before, run(&functions, "%carried", &[4, 3])), (vec![12], vec![12]), "four rounds of adding three")
            .expect("the promoted loop computes what the slot did");
    }
}

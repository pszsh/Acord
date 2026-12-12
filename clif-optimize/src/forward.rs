use std::collections::BTreeSet;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::{
    Block, Function, Inst, InstBuilder, InstructionData, Opcode, StackSlot, Type, Value, types,
};

fn tested_first(func: &Function, inst: Inst) -> usize {
    usize::from(matches!(func.dfg.insts[inst], InstructionData::Brif { .. } | InstructionData::CondTrap { .. }))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Shape {
    offset: i64,
    bytes: i64,
    narrowed: bool,
}

impl Shape {
    fn overlaps(self, offset: i64, bytes: i64) -> bool {
        self.offset < offset + bytes && offset < self.offset + self.bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Known {
    shape: Shape,
    value: Value,
}

#[derive(Default)]
struct State {
    known: HashMap<StackSlot, Vec<Known>>,
}

#[derive(Clone, Copy)]
struct Place {
    slot: StackSlot,
    offset: Option<i64>,
}

struct Slots {
    place: HashMap<Value, Place>,
    escaped: HashSet<StackSlot>,
    boundaries: HashMap<StackSlot, BTreeSet<i64>>,
}

fn narrowed_bytes(opcode: Opcode) -> Option<i64> {
    match opcode {
        Opcode::Istore8 => Some(1),
        Opcode::Istore16 => Some(2),
        Opcode::Istore32 => Some(4),
        _ => None,
    }
}

fn read_back(opcode: Opcode) -> Option<(Type, Opcode)> {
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

pub(crate) fn access_bytes(func: &Function, inst: Inst) -> Option<i64> {
    match func.dfg.insts[inst] {
        InstructionData::Store { opcode: Opcode::Store, args: [value, _], .. } => Some(i64::from(func.dfg.value_type(value).bytes())),
        InstructionData::Store { opcode, .. } => narrowed_bytes(opcode),
        InstructionData::Load { opcode, .. } => match read_back(opcode) {
            Some((narrow, _)) => Some(i64::from(narrow.bytes())),
            None => Some(i64::from(func.dfg.value_type(func.dfg.first_result(inst)).bytes())),
        },
        _ => None,
    }
}

pub(crate) fn address_of(func: &Function, inst: Inst) -> Option<Value> {
    match func.dfg.insts[inst] {
        InstructionData::Store { args: [_, address], .. } => Some(address),
        InstructionData::Load { arg, .. } => Some(arg),
        _ => None,
    }
}

pub(crate) fn immediate_offset(func: &Function, inst: Inst) -> i64 {
    match func.dfg.insts[inst] {
        InstructionData::Store { offset, .. } | InstructionData::Load { offset, .. } => i64::from(i32::from(offset)),
        _ => 0,
    }
}

fn accessed(slots: &Slots, func: &Function, inst: Inst) -> Option<Place> {
    let address = address_of(func, inst)?;
    let place = slots.place.get(&address)?;
    Some(Place { slot: place.slot, offset: place.offset.map(|at| at + immediate_offset(func, inst)) })
}

fn constant_of(func: &Function, value: Value) -> Option<i64> {
    let def = func.dfg.value_def(func.dfg.resolve_aliases(value)).inst()?;
    match func.dfg.insts[def] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn surveyed(func: &Function, order: &[Block]) -> Slots {
    let mut constant: HashMap<Value, i64> = HashMap::default();
    let mut place: HashMap<Value, Place> = HashMap::default();
    let mut escaped: HashSet<StackSlot> = HashSet::default();
    for &block in order {
        for inst in func.layout.block_insts(block) {
            match func.dfg.insts[inst] {
                InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => {
                    constant.insert(func.dfg.first_result(inst), imm.bits());
                }
                InstructionData::StackAddr { opcode: Opcode::StackAddr, stack_slot, offset } => {
                    place.insert(func.dfg.first_result(inst), Place { slot: stack_slot, offset: Some(i64::from(offset)) });
                }
                InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] } if place.contains_key(&a) != place.contains_key(&b) => {
                    let (base, other) = if place.contains_key(&a) { (place[&a], b) } else { (place[&b], a) };
                    let offset = base.offset.zip(constant.get(&other)).map(|(at, step)| at + step);
                    place.insert(func.dfg.first_result(inst), Place { slot: base.slot, offset });
                }
                InstructionData::Load { arg, flags, .. } if place.contains_key(&arg) => {
                    if func.dfg.mem_flags[flags].explicit_endianness().is_some() {
                        escaped.insert(place[&arg].slot);
                    }
                }
                InstructionData::Store { args: [value, address], flags, .. } if place.contains_key(&address) => {
                    if let Some(leaked) = place.get(&value) {
                        escaped.insert(leaked.slot);
                    }
                    if func.dfg.mem_flags[flags].explicit_endianness().is_some() {
                        escaped.insert(place[&address].slot);
                    }
                }
                InstructionData::IntCompare { opcode: Opcode::Icmp, .. } => {}
                _ => {
                    for value in func.dfg.inst_values(inst).skip(tested_first(func, inst)) {
                        if let Some(leaked) = place.get(&value) {
                            escaped.insert(leaked.slot);
                        }
                    }
                }
            }
        }
    }
    let mut slots = Slots { place, escaped, boundaries: HashMap::default() };
    for &block in order {
        for inst in func.layout.block_insts(block) {
            let (Some(Place { slot, offset: Some(offset) }), Some(bytes)) = (accessed(&slots, func, inst), access_bytes(func, inst)) else { continue };
            slots.boundaries.entry(slot).or_default().extend([offset, offset + bytes]);
        }
    }
    slots
}

fn pieces(func: &mut Function, before: Inst, cuts: &[i64], constant: i64, ty: Type) -> Vec<Known> {
    cuts.windows(2)
        .map(|pair| {
            let bits = constant >> (8 * (pair[0] - cuts[0]));
            let value = FuncCursor::new(func).at_inst(before).ins().iconst(ty, bits);
            Known { shape: Shape { offset: pair[0], bytes: pair[1] - pair[0], narrowed: true }, value }
        })
        .collect()
}

fn cut_at(slots: &Slots, slot: StackSlot, start: i64, end: i64) -> Option<Vec<i64>> {
    let inside = slots.boundaries.get(&slot).map(|found| found.range(start + 1..end).copied().collect::<Vec<_>>()).unwrap_or_default();
    let cuts: Vec<i64> = std::iter::once(start).chain(inside).chain(std::iter::once(end)).collect();
    cuts.windows(2).all(|pair| matches!(pair[1] - pair[0], 1 | 2 | 4)).then_some(cuts)
}

struct Written {
    slot: StackSlot,
    offset: i64,
    bytes: i64,
    value: Value,
    narrowed: bool,
}

fn stored(func: &mut Function, inst: Inst, slots: &Slots, written: Written, known: &mut Vec<Known>) {
    let Written { slot, offset, bytes, value, narrowed } = written;
    let partial: Vec<Known> = known.iter().filter(|entry| entry.shape.overlaps(offset, bytes)).copied().collect();
    known.retain(|entry| !entry.shape.overlaps(offset, bytes));
    for entry in partial {
        let Some(constant) = constant_of(func, entry.value) else { continue };
        let ty = func.dfg.value_type(entry.value);
        let ends = [(entry.shape.offset, offset), (offset + bytes, entry.shape.offset + entry.shape.bytes)];
        for (start, end) in ends.into_iter().filter(|(start, end)| start < end) {
            if let Some(cuts) = cut_at(slots, slot, start, end) {
                let shifted = constant >> (8 * (start - entry.shape.offset));
                known.extend(pieces(func, inst, &cuts, shifted, ty));
            }
        }
    }
    let inner = slots.boundaries.get(&slot).is_some_and(|found| found.range(offset + 1..offset + bytes).next().is_some());
    let split = constant_of(func, value).filter(|_| inner).zip(cut_at(slots, slot, offset, offset + bytes));
    match split {
        Some((constant, cuts)) => {
            let ty = func.dfg.value_type(value);
            known.extend(pieces(func, inst, &cuts, constant, ty));
        }
        None => known.push(Known { shape: Shape { offset, bytes, narrowed }, value }),
    }
}

fn forwarded(func: &Function, inst: Inst, entry: &Known) -> Option<(Value, Option<(Type, Opcode)>)> {
    let wide = func.dfg.value_type(func.dfg.first_result(inst));
    match (func.dfg.insts[inst].opcode(), entry.shape.narrowed) {
        (Opcode::Load, false) if func.dfg.value_type(entry.value) == wide => Some((entry.value, None)),
        (opcode, true) => {
            let (narrow, extend) = read_back(opcode)?;
            (i64::from(narrow.bytes()) == entry.shape.bytes).then_some((entry.value, Some((narrow, extend))))
        }
        _ => None,
    }
}

type Forward = (Inst, Value, Option<(Type, Opcode)>);

fn step(func: &mut Function, inst: Inst, slots: &Slots, state: &mut State, forwards: &mut Vec<Forward>) {
    let Some(Place { slot, offset }) = accessed(slots, func, inst) else { return };
    if slots.escaped.contains(&slot) {
        return;
    }
    let opcode = func.dfg.insts[inst].opcode();
    let bytes = access_bytes(func, inst);
    let known = state.known.entry(slot).or_default();
    match (opcode.can_store(), offset, bytes) {
        (true, Some(offset), Some(bytes)) => {
            let InstructionData::Store { args: [value, _], .. } = func.dfg.insts[inst] else { return };
            stored(func, inst, slots, Written { slot, offset, bytes, value, narrowed: opcode != Opcode::Store }, known);
        }
        (true, _, _) => known.clear(),
        (false, Some(offset), Some(bytes)) => {
            let exact = known.iter().find(|entry| entry.shape.offset == offset && entry.shape.bytes == bytes).and_then(|entry| forwarded(func, inst, entry));
            if let Some((value, extend)) = exact {
                forwards.push((inst, value, extend));
                return;
            }
            known.retain(|entry| !entry.shape.overlaps(offset, bytes));
            if opcode == Opcode::Load {
                known.push(Known { shape: Shape { offset, bytes, narrowed: false }, value: func.dfg.first_result(inst) });
            }
        }
        (false, _, _) => {}
    }
}

fn holder(func: &Function, state: &State, slot: StackSlot, shape: Shape, ty: Type) -> Option<Value> {
    state.known.get(&slot)?.iter().find(|entry| entry.shape == shape && func.dfg.value_type(entry.value) == ty).map(|entry| entry.value)
}

fn joined(func: &Function, preds: &[Block], outs: &HashMap<Block, State>) -> State {
    let mut state = State::default();
    let mut shapes: Vec<(StackSlot, Shape, Type)> = Vec::new();
    for pred in preds {
        for (&slot, known) in &outs[pred].known {
            for entry in known {
                let key = (slot, entry.shape, func.dfg.value_type(entry.value));
                if !shapes.contains(&key) {
                    shapes.push(key);
                }
            }
        }
    }
    for (slot, shape, ty) in shapes {
        let held: Option<Vec<Value>> = preds.iter().map(|pred| holder(func, &outs[pred], slot, shape, ty)).collect();
        let Some(held) = held.filter(|held| held.iter().all(|&value| value == held[0])) else { continue };
        state.known.entry(slot).or_default().push(Known { shape, value: held[0] });
    }
    state
}

fn forward(func: &mut Function, forwards: Vec<Forward>) {
    for (inst, value, extend) in forwards {
        let result = func.dfg.first_result(inst);
        let value = match extend {
            None => value,
            Some((narrow, extend)) => {
                let wide = func.dfg.value_type(result);
                let mut cursor = FuncCursor::new(func).at_inst(inst);
                let narrowed = cursor.ins().ireduce(narrow, value);
                match extend {
                    Opcode::Sextend => cursor.ins().sextend(wide, narrowed),
                    _ => cursor.ins().uextend(wide, narrowed),
                }
            }
        };
        func.dfg.detach_inst_results(inst);
        func.dfg.change_to_alias(result, value);
        func.layout.remove_inst(inst);
    }
}

pub(crate) fn forward_slot_values(func: &mut Function) -> usize {
    func.dfg.resolve_all_aliases();
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let order: Vec<Block> = domtree.cfg_rpo().copied().collect();
    let slots = surveyed(func, &order);
    let mut forwards: Vec<Forward> = Vec::new();
    let mut outs: HashMap<Block, State> = HashMap::default();
    for &block in &order {
        let preds: Vec<Block> = cfg.pred_iter(block).map(|pred| pred.block).filter(|&pred| domtree.is_reachable(pred)).collect();
        let joinable = preds.iter().all(|pred| outs.contains_key(pred));
        let mut state = match joinable {
            true => joined(func, &preds, &outs),
            false => State::default(),
        };
        let insts: Vec<Inst> = func.layout.block_insts(block).collect();
        for inst in insts {
            step(func, inst, &slots, &mut state, &mut forwards);
        }
        outs.insert(block, state);
    }
    let count = forwards.len();
    forward(func, forwards);
    count
}

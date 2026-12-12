use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::entity::PrimaryMap;
use cranelift_codegen::ir::{Function, InstructionData, StackSlot};

#[derive(Clone, Default)]
pub struct Overlaps {
    at: HashMap<StackSlot, usize>,
    rows: Vec<Vec<u64>>,
}

pub(crate) struct Inlined<'a> {
    pub first: u32,
    pub slots: u32,
    pub overlaps: &'a Overlaps,
    pub within_inlined_code: bool,
}

impl Overlaps {
    pub fn new(slots: &[StackSlot], overlap: impl Fn(usize, usize) -> bool) -> Self {
        let words = slots.len().div_ceil(64);
        let rows = (0..slots.len())
            .map(|a| {
                let mut row = vec![0u64; words];
                for b in 0..slots.len() {
                    if overlap(a, b) {
                        row[b / 64] |= 1 << (b % 64);
                    }
                }
                row
            })
            .collect();
        let at = slots.iter().enumerate().map(|(index, &slot)| (slot, index)).collect();
        Overlaps { at, rows }
    }

    pub(crate) fn with_inlined(&self, copies: &[Inlined<'_>]) -> Overlaps {
        let own = self.rows.len();
        let total = own + copies.iter().map(|copy| copy.slots as usize).sum::<usize>();
        let words = total.div_ceil(64);
        let mut rows = Vec::with_capacity(total);
        for row in &self.rows {
            let mut wide = vec![0u64; words];
            wide[..row.len()].copy_from_slice(row);
            fill(&mut wide, own, total);
            rows.push(wide);
        }
        let mut at = self.at.clone();
        let mut start = own;
        for copy in copies {
            let origins: Vec<Option<usize>> =
                (0..copy.slots).map(|index| copy.overlaps.at.get(&StackSlot::from_u32(index)).copied()).collect();
            for (index, &origin) in origins.iter().enumerate() {
                let mut wide = vec![0u64; words];
                fill(&mut wide, 0, own);
                for (other, &with) in origins.iter().enumerate() {
                    let overlap = match (origin, with) {
                        (Some(a), Some(b)) => copy.overlaps.rows[a][b / 64] & (1 << (b % 64)) != 0,
                        _ => true,
                    };
                    if overlap {
                        let bit = start + other;
                        wide[bit / 64] |= 1 << (bit % 64);
                    }
                }
                rows.push(wide);
                at.insert(StackSlot::from_u32(copy.first + index as u32), start + index);
            }
            start += origins.len();
        }
        let ranges: Vec<(usize, usize, bool)> = copies
            .iter()
            .scan(own, |start, copy| {
                let range = (*start, *start + copy.slots as usize, copy.within_inlined_code);
                *start = range.1;
                Some(range)
            })
            .collect();
        let mut within_inlined_code = vec![0u64; words];
        for &(first, end, within) in &ranges {
            if within {
                fill(&mut within_inlined_code, first, end);
            }
        }
        for &(first, end, within) in &ranges {
            for row in &mut rows[first..end] {
                match within {
                    true => {
                        fill(row, own, first);
                        fill(row, end, total);
                    }
                    false => {
                        for (word, bits) in row.iter_mut().zip(&within_inlined_code) {
                            *word |= bits;
                        }
                    }
                }
            }
        }
        Overlaps { at, rows }
    }

    pub(crate) fn fingerprint(&self, state: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let mut at: Vec<(u32, usize)> = self.at.iter().map(|(slot, &row)| (slot.as_u32(), row)).collect();
        at.sort_unstable();
        at.hash(state);
        self.rows.hash(state);
    }

    fn renumbered(&self, kept: &[StackSlot]) -> Overlaps {
        let rows: Vec<Option<usize>> = kept.iter().map(|slot| self.at.get(slot).copied()).collect();
        let slots: Vec<StackSlot> = (0..kept.len() as u32).map(StackSlot::from_u32).collect();
        Overlaps::new(&slots, |a, b| match (rows[a], rows[b]) {
            (Some(x), Some(y)) => self.rows[x][y / 64] & (1 << (y % 64)) != 0,
            _ => true,
        })
    }

    fn apart(&self, a: StackSlot, b: StackSlot) -> bool {
        match (self.at.get(&a), self.at.get(&b)) {
            (Some(&a), Some(&b)) => self.rows[a][b / 64] & (1 << (b % 64)) == 0,
            _ => false,
        }
    }

    fn hand_over(&mut self, member: StackSlot, place: StackSlot) {
        let m = self.at.remove(&member).expect("a slot that shares is in the table");
        let p = self.at[&place];
        let held = self.rows[m].clone();
        for (word, bits) in self.rows[p].iter_mut().zip(&held) {
            *word |= bits;
        }
        for row in &mut self.rows {
            if row[m / 64] & (1 << (m % 64)) != 0 {
                row[p / 64] |= 1 << (p % 64);
            }
        }
    }
}

fn fill(row: &mut [u64], from: usize, to: usize) {
    for bit in from..to.min(from.next_multiple_of(64)) {
        row[bit / 64] |= 1 << (bit % 64);
    }
    let first_whole = from.next_multiple_of(64);
    if first_whole >= to {
        return;
    }
    for word in &mut row[first_whole / 64..to / 64] {
        *word = u64::MAX;
    }
    for bit in (to / 64 * 64).max(first_whole)..to {
        row[bit / 64] |= 1 << (bit % 64);
    }
}

pub(crate) fn without_dead_slots(func: &Function, overlaps: &Overlaps) -> (Function, Overlaps) {
    assert!(func.debug_tags.is_empty(), "a body kept for inlining carries no debug tags, which could name the slots it renumbers");
    let mut func = func.clone();
    let insts: Vec<_> = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).collect();
    let mut kept: Vec<StackSlot> = insts
        .iter()
        .filter_map(|&inst| match func.dfg.insts[inst] {
            InstructionData::StackAddr { stack_slot, .. } => Some(stack_slot),
            _ => None,
        })
        .collect();
    kept.sort();
    kept.dedup();
    let mut slots = PrimaryMap::new();
    let renumbered: HashMap<StackSlot, StackSlot> = kept.iter().map(|&old| (old, slots.push(func.sized_stack_slots[old].clone()))).collect();
    func.sized_stack_slots = slots;
    for inst in insts {
        if let InstructionData::StackAddr { stack_slot, .. } = &mut func.dfg.insts[inst] {
            *stack_slot = renumbered[stack_slot];
        }
    }
    (func, overlaps.renumbered(&kept))
}

pub(crate) fn share_stack_slots(func: &mut Function, overlaps: &mut Overlaps) -> usize {
    let addressed: HashSet<StackSlot> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter_map(|inst| match func.dfg.insts[inst] {
            InstructionData::StackAddr { stack_slot, .. } => Some(stack_slot),
            _ => None,
        })
        .collect();
    let mut candidates: Vec<StackSlot> = func
        .sized_stack_slots
        .keys()
        .filter(|&slot| addressed.contains(&slot) && func.sized_stack_slots[slot].size > 0)
        .collect();
    candidates.sort_by_key(|&slot| std::cmp::Reverse(func.sized_stack_slots[slot].size));

    let mut groups: Vec<Vec<StackSlot>> = Vec::new();
    for slot in candidates {
        match groups.iter_mut().find(|group| group.iter().all(|&member| overlaps.apart(member, slot))) {
            Some(group) => group.push(slot),
            None => groups.push(vec![slot]),
        }
    }

    let mut moved: HashMap<StackSlot, StackSlot> = HashMap::default();
    for group in groups.iter().filter(|group| group.len() > 1) {
        let place = group[0];
        let align_shift = group.iter().map(|&member| func.sized_stack_slots[member].align_shift).max();
        func.sized_stack_slots[place].align_shift = align_shift.expect("a group has members");
        for &member in &group[1..] {
            func.sized_stack_slots[member].size = 0;
            moved.insert(member, place);
            overlaps.hand_over(member, place);
        }
    }

    let insts: Vec<_> = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).collect();
    for inst in insts {
        if let InstructionData::StackAddr { stack_slot, .. } = &mut func.dfg.insts[inst]
            && let Some(&place) = moved.get(stack_slot)
        {
            *stack_slot = place;
        }
    }
    moved.len()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{Function, StackSlot};
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::{Overlaps, share_stack_slots};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn run(functions: &[Function], name: &str, args: &[i64]) -> i64 {
        let mut store = FunctionStore::default();
        for func in functions {
            store.add(func.name.to_string(), func);
        }
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        let args: Vec<DataValue> = args.iter().map(|&arg| DataValue::I64(arg)).collect();
        match interpreter.call_by_name(name, &args).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results.as_slice() {
                [DataValue::I64(value)] => *value,
                other => panic!("one i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn slot_bytes(func: &Function) -> u32 {
        func.sized_stack_slots.values().map(|slot| slot.size).sum()
    }

    fn slot(index: u32) -> StackSlot {
        StackSlot::from_u32(index)
    }

    fn shared(text: &str, name: &str, overlaps: &mut Overlaps) -> (usize, u32, i64) {
        let mut functions = cranelift_reader::parse_functions(text).expect("the test's CLIF parses");
        let before = run(&functions, name, &[3, 4]);
        let func = functions.iter_mut().find(|func| func.name.to_string() == name).expect("the named function");
        let moved = share_stack_slots(func, overlaps);
        cranelift_codegen::verify_function(func, &settings::Flags::new(settings::builder()))
            .expect("the function passes the verifier after sharing");
        let bytes = slot_bytes(func);
        let after = run(&functions, name, &[3, 4]);
        assert_eq!(before, after, "{name} computes the same after sharing as before");
        (moved, bytes, after)
    }

    const TWO: &str = "
function %write(i64, i64) {
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}

function %apart(i64, i64) -> i64 {
    ss0 = explicit_slot 16
    ss1 = explicit_slot 16
    sig0 = (i64, i64)
    fn0 = %write sig0

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    call fn0(v2, v0)
    v3 = load.i64 notrap v2
    v4 = stack_addr.i64 ss1
    call fn0(v4, v1)
    v5 = load.i64 notrap v4
    v6 = iadd v3, v5
    return v6
}

function %together(i64, i64) -> i64 {
    ss0 = explicit_slot 16
    ss1 = explicit_slot 16
    sig0 = (i64, i64)
    fn0 = %write sig0

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    call fn0(v2, v0)
    v4 = stack_addr.i64 ss1
    call fn0(v4, v1)
    v3 = load.i64 notrap v2
    v5 = load.i64 notrap v4
    v6 = iadd v3, v5
    return v6
}
";

    #[test]
    fn two_slots_never_live_together_take_one_place() {
        let mut apart = Overlaps::new(&[slot(0), slot(1)], |a, b| a == b);
        is(shared(TWO, "%apart", &mut apart), (1, 16, 7), "two slots the table keeps apart")
            .expect("the second slot takes the first one's place, the frame holds one slot of sixteen bytes, and the sum is unchanged");

        let mut together = Overlaps::new(&[slot(0), slot(1)], |_, _| true);
        is(shared(TWO, "%together", &mut together), (0, 32, 7), "two slots the table marks live together")
            .expect("a slot read after the other is written keeps its own place, so both values reach the sum");
    }

    #[test]
    fn a_slot_the_table_does_not_know_shares_with_nothing() {
        let mut half = Overlaps::new(&[slot(0)], |_, _| false);
        is(shared(TWO, "%apart", &mut half), (0, 32, 7), "a slot missing from the table")
            .expect("a slot with no storage marks, such as a temporary, overlaps everything and keeps its place");
    }

    const ALIGNED: &str = "
function %write(i64, i64) {
block0(v0: i64, v1: i64):
    store notrap v1, v0
    return
}

function %apart(i64, i64) -> i64 {
    ss0 = explicit_slot 32, align = 8
    ss1 = explicit_slot 8, align = 16
    sig0 = (i64, i64)
    fn0 = %write sig0

block0(v0: i64, v1: i64):
    v2 = stack_addr.i64 ss0
    call fn0(v2, v0)
    v3 = load.i64 notrap v2
    v4 = stack_addr.i64 ss1
    call fn0(v4, v1)
    v5 = load.i64 notrap v4
    v6 = iadd v3, v5
    return v6
}
";

    #[test]
    fn a_shared_place_takes_the_largest_size_and_the_strictest_alignment() {
        let mut apart = Overlaps::new(&[slot(0), slot(1)], |a, b| a == b);
        let mut functions = cranelift_reader::parse_functions(ALIGNED).expect("the test's CLIF parses");
        let func = functions.iter_mut().find(|func| func.name.to_string() == "%apart").expect("the named function");
        share_stack_slots(func, &mut apart);
        let place = &func.sized_stack_slots[slot(0)];
        is((place.size, place.align_shift, slot_bytes(func)), (32, 4, 32), "the place two slots share")
            .expect("the thirty-two byte slot holds both, aligned to the sixteen bytes the smaller one needs");
    }
}

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::loop_analysis::LoopAnalysis;
use cranelift_codegen::ir::condcodes::{CondCode, IntCC};
use cranelift_codegen::ir::{types, Block, BlockArg, Function, Inst, InstBuilder, InstructionData, Opcode, Type, Value, ValueDef};

const VISITS_PER_BLOCK: usize = 64;
const WIDEN_AFTER: usize = 3;
const NARROWINGS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Interval {
    lo: i128,
    hi: i128,
}

impl Interval {
    fn exactly(k: i128) -> Interval {
        Interval { lo: k, hi: k }
    }

    fn of_type(ty: Type) -> Interval {
        let bits = ty.bits().clamp(1, 64);
        Interval { lo: -(1i128 << (bits - 1)), hi: (1i128 << (bits - 1)) - 1 }
    }

    fn within(self, ty: Type) -> bool {
        let whole = Interval::of_type(ty);
        self.lo >= whole.lo && self.hi <= whole.hi
    }

    fn or_whole(self, ty: Type) -> Interval {
        match self.within(ty) {
            true => self,
            false => Interval::of_type(ty),
        }
    }

    fn join(self, other: Interval) -> Interval {
        Interval { lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }

    fn meet(self, other: Interval) -> Interval {
        let met = Interval { lo: self.lo.max(other.lo), hi: self.hi.min(other.hi) };
        match met.lo <= met.hi {
            true => met,
            false => self,
        }
    }

    fn singleton(self) -> Option<i128> {
        (self.lo == self.hi).then_some(self.lo)
    }

    fn plus(self, other: Interval) -> Interval {
        Interval { lo: self.lo.saturating_add(other.lo), hi: self.hi.saturating_add(other.hi) }
    }

    fn minus(self, other: Interval) -> Interval {
        Interval { lo: self.lo.saturating_sub(other.hi), hi: self.hi.saturating_sub(other.lo) }
    }

    fn times(self, other: Interval) -> Interval {
        let corners = [self.lo.saturating_mul(other.lo), self.lo.saturating_mul(other.hi), self.hi.saturating_mul(other.lo), self.hi.saturating_mul(other.hi)];
        Interval { lo: *corners.iter().min().expect("four corners"), hi: *corners.iter().max().expect("four corners") }
    }
}

fn signed(bits: i64, ty: Type) -> i128 {
    let width = ty.bits();
    let shift = 128 - width;
    ((bits as i128) << shift) >> shift
}

fn tracked(ty: Type) -> bool {
    ty.is_int() && ty.bits() <= 64
}

type Edge = (Block, Vec<BlockArg>, Vec<(Value, Interval)>);

struct Visited {
    changed: bool,
    moved: Vec<Value>,
}

struct Links {
    downstream: Vec<Vec<usize>>,
    readers: HashMap<Value, Vec<usize>>,
    successors: Vec<Vec<usize>>,
}

struct Solver<'f> {
    func: &'f Function,
    cfg: &'f ControlFlowGraph,
    domtree: &'f DominatorTree,
    order: Vec<Block>,
    place: HashMap<Block, usize>,
    results: HashMap<Value, Interval>,
    params: HashMap<Value, Interval>,
    visited: HashSet<Block>,
    entered: HashMap<Block, Vec<(Value, Interval)>>,
    refined: HashMap<Value, Vec<Block>>,
    thresholds: Vec<i128>,
}

fn compared_constants(func: &Function) -> Vec<i128> {
    let mut found = Vec::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            let args = match func.dfg.insts[inst] {
                InstructionData::IntCompare { args, .. } | InstructionData::Binary { opcode: Opcode::Isub, args } => args,
                _ => continue,
            };
            for arg in args {
                let ValueDef::Result(def, _) = func.dfg.value_def(func.dfg.resolve_aliases(arg)) else { continue };
                if let InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } = func.dfg.insts[def] {
                    found.push(signed(imm.bits(), func.dfg.value_type(arg)));
                }
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

impl Solver<'_> {
    fn widened(&self, old: Interval, found: Interval, ty: Type, first: bool) -> Interval {
        let whole = Interval::of_type(ty);
        let up = |v: i128| match first {
            true => self.thresholds.get(self.thresholds.partition_point(|&t| t < v)).copied().filter(|&t| t <= whole.hi).unwrap_or(whole.hi),
            false => whole.hi,
        };
        let down = |v: i128| match first {
            true => self.thresholds[..self.thresholds.partition_point(|&t| t <= v)].last().copied().filter(|&t| t >= whole.lo).unwrap_or(whole.lo),
            false => whole.lo,
        };
        Interval {
            lo: if found.lo < old.lo { down(found.lo) } else { old.lo },
            hi: if found.hi > old.hi { up(found.hi) } else { old.hi },
        }
    }

    fn base(&self, v: Value) -> Interval {
        let ty = self.func.dfg.value_type(v);
        let found = match self.func.dfg.value_def(v) {
            ValueDef::Param(..) => self.params.get(&v).copied(),
            _ => self.results.get(&v).copied(),
        };
        found.unwrap_or_else(|| Interval::of_type(ty))
    }

    fn at(&self, block: Block, v: Value) -> Interval {
        let v = self.func.dfg.resolve_aliases(v);
        let base = self.base(v);
        match self.fact(block, v) {
            Some(fact) => base.meet(fact),
            None => base,
        }
    }

    fn fact(&self, block: Block, v: Value) -> Option<Interval> {
        let mut held: Option<Interval> = None;
        for &up in self.refined.get(&v)? {
            if !self.domtree.block_dominates(up, block) {
                continue;
            }
            for &(_, fact) in self.entered[&up].iter().filter(|(w, _)| *w == v) {
                held = Some(held.map_or(fact, |h| h.meet(fact)));
            }
        }
        held
    }

    fn enter(&mut self, block: Block, own: Vec<(Value, Interval)>) -> Vec<Value> {
        let had = self.entered.get(&block).cloned().unwrap_or_default();
        if had == own {
            return Vec::new();
        }
        let mut moved: Vec<Value> = had.iter().chain(&own).map(|&(v, _)| v).collect();
        moved.sort();
        moved.dedup();
        for &(v, _) in &had {
            if let Some(blocks) = self.refined.get_mut(&v) {
                blocks.retain(|&b| b != block);
            }
        }
        for &(v, _) in &own {
            let blocks = self.refined.entry(v).or_default();
            if !blocks.contains(&block) {
                let at = self.place[&block];
                let slot = blocks.partition_point(|b| self.place[b] < at);
                blocks.insert(slot, block);
            }
        }
        self.entered.insert(block, own);
        moved
    }

    fn constant(&self, v: Value) -> Option<i128> {
        let v = self.func.dfg.resolve_aliases(v);
        let ValueDef::Result(inst, _) = self.func.dfg.value_def(v) else { return None };
        match self.func.dfg.insts[inst] {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(signed(imm.bits(), self.func.dfg.value_type(v))),
            _ => None,
        }
    }

    fn defining(&self, v: Value) -> Option<Inst> {
        match self.func.dfg.value_def(self.func.dfg.resolve_aliases(v)) {
            ValueDef::Result(inst, _) => Some(inst),
            _ => None,
        }
    }

    fn checked_math(&self, block: Block, opcode: Opcode, args: [Value; 2]) -> Option<Interval> {
        let (a, b) = (self.at(block, args[0]), self.at(block, args[1]));
        match opcode {
            Opcode::SaddOverflow => Some(a.plus(b)),
            Opcode::SsubOverflow => Some(a.minus(b)),
            Opcode::SmulOverflow => Some(a.times(b)),
            Opcode::UaddOverflow if a.lo >= 0 && b.lo >= 0 => Some(a.plus(b)),
            Opcode::UsubOverflow if a.lo >= 0 && b.lo >= 0 => Some(a.minus(b)),
            Opcode::UmulOverflow if a.lo >= 0 && b.lo >= 0 => Some(a.times(b)),
            _ => None,
        }
    }

    fn unsigned_fits(&self, block: Block, opcode: Opcode, args: [Value; 2]) -> bool {
        let unsigned = Interval { lo: 0, hi: (1i128 << 64) - 1 };
        let flag = |v: Value| {
            let x = self.at(block, v);
            x.lo >= 0 && x.hi <= 1
        };
        if opcode == Opcode::UmulOverflow && (flag(args[0]) || flag(args[1])) {
            return true;
        }
        matches!(opcode, Opcode::UaddOverflow | Opcode::UsubOverflow | Opcode::UmulOverflow)
            && self.checked_math(block, opcode, args).is_some_and(|math| math.lo >= unsigned.lo && math.hi <= unsigned.hi)
    }

    fn shift_amount(&self, block: Block, v: Value, ty: Type) -> Option<i128> {
        self.at(block, v).singleton().map(|k| k.rem_euclid(i128::from(ty.bits())))
    }

    fn transfer(&self, block: Block, inst: Inst) -> Vec<Interval> {
        let dfg = &self.func.dfg;
        let results = dfg.inst_results(inst);
        let Some(&first) = results.first() else { return Vec::new() };
        let ty = dfg.value_type(first);
        let whole = Interval::of_type(ty);
        let of = |v: Value| self.at(block, v);
        let one = match dfg.insts[inst] {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Interval::exactly(signed(imm.bits(), ty)),
            InstructionData::IntCompare { .. } => Interval { lo: 0, hi: 1 },
            InstructionData::Binary { opcode, args } => match opcode {
                Opcode::Iadd => of(args[0]).plus(of(args[1])).or_whole(ty),
                Opcode::Isub => match self.remainder(block, args) {
                    Some(found) => found,
                    None => of(args[0]).minus(of(args[1])).or_whole(ty),
                },
                Opcode::Imul => of(args[0]).times(of(args[1])).or_whole(ty),
                Opcode::UaddOverflow | Opcode::UsubOverflow | Opcode::UmulOverflow => {
                    let flag = match self.unsigned_fits(block, opcode, args) {
                        true => Interval::exactly(0),
                        false => Interval { lo: 0, hi: 1 },
                    };
                    let math = self.checked_math(block, opcode, args).filter(|_| flag.hi == 0);
                    return vec![math.map_or(whole, |m| m.or_whole(ty)), flag];
                }
                Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow => {
                    if let Some(between) = self.between(block, opcode, args) {
                        return vec![between, Interval::exactly(0)];
                    }
                    let math = self.checked_math(block, opcode, args).expect("a checked operation");
                    return vec![math.or_whole(ty), if math.within(ty) { Interval::exactly(0) } else { Interval { lo: 0, hi: 1 } }];
                }
                Opcode::Sshr => match self.shift_amount(block, args[1], ty) {
                    Some(k) => Interval { lo: of(args[0]).lo >> k, hi: of(args[0]).hi >> k },
                    None => whole,
                },
                Opcode::Ushr => match (self.shift_amount(block, args[1], ty), of(args[0])) {
                    (Some(k), x) if x.lo >= 0 => Interval { lo: x.lo >> k, hi: x.hi >> k },
                    (Some(k), _) if k > 0 => Interval { lo: 0, hi: (1i128 << (ty.bits() as i128 - k)) - 1 },
                    _ => whole,
                },
                Opcode::Ishl => match self.shift_amount(block, args[1], ty) {
                    Some(k) => Interval { lo: of(args[0]).lo << k, hi: of(args[0]).hi << k }.or_whole(ty),
                    None => whole,
                },
                Opcode::Band => {
                    let (a, b) = (of(args[0]), of(args[1]));
                    match (a.lo >= 0, b.lo >= 0) {
                        (true, true) => Interval { lo: 0, hi: a.hi.min(b.hi) },
                        (true, false) => Interval { lo: 0, hi: a.hi },
                        (false, true) => Interval { lo: 0, hi: b.hi },
                        (false, false) => whole,
                    }
                }
                Opcode::Smin => {
                    let (a, b) = (of(args[0]), of(args[1]));
                    Interval { lo: a.lo.min(b.lo), hi: a.hi.min(b.hi) }
                }
                Opcode::Smax => {
                    let (a, b) = (of(args[0]), of(args[1]));
                    Interval { lo: a.lo.max(b.lo), hi: a.hi.max(b.hi) }
                }
                Opcode::Sdiv => match of(args[1]).singleton() {
                    Some(k) if k > 0 => Interval { lo: of(args[0]).lo / k, hi: of(args[0]).hi / k },
                    _ => whole,
                },
                Opcode::Srem => match (of(args[1]).singleton(), of(args[0])) {
                    (Some(k), x) if k > 0 && x.lo >= 0 => Interval { lo: 0, hi: (k - 1).min(x.hi) },
                    (Some(k), x) if k > 0 => Interval { lo: -(k - 1), hi: (k - 1).min(x.hi.max(0)) },
                    _ => whole,
                },
                _ => whole,
            },
            InstructionData::Unary { opcode, arg } => match opcode {
                Opcode::Uextend => {
                    let from = dfg.value_type(arg);
                    let x = of(arg);
                    match x.lo >= 0 {
                        true => x,
                        false => Interval { lo: 0, hi: (1i128 << from.bits()) - 1 },
                    }
                }
                Opcode::Sextend => of(arg),
                Opcode::Ireduce => of(arg).or_whole(ty),
                Opcode::Ineg => Interval { lo: -of(arg).hi, hi: -of(arg).lo }.or_whole(ty),
                Opcode::Clz | Opcode::Ctz | Opcode::Popcnt => Interval { lo: 0, hi: i128::from(ty.bits()) },
                _ => whole,
            },
            InstructionData::Ternary { opcode: Opcode::Select, args } => of(args[1]).join(of(args[2])),
            _ => whole,
        };
        let mut all = vec![one];
        all.extend(results[1..].iter().map(|&r| Interval::of_type(dfg.value_type(r))));
        all
    }

    fn shifted_right(&self, v: Value) -> Option<Value> {
        match self.func.dfg.insts[self.defining(v)?] {
            InstructionData::Binary { opcode: Opcode::Sshr, args: [x, _] } => Some(self.func.dfg.resolve_aliases(x)),
            _ => None,
        }
    }

    fn subtracted_without_wrapping(&self, block: Block, v: Value) -> Option<(Value, Value)> {
        let inst = self.defining(v)?;
        if self.func.dfg.inst_results(inst)[0] != self.func.dfg.resolve_aliases(v) {
            return None;
        }
        let (opcode, [a, b]) = self.summed_without_wrapping(block, inst)?;
        let r = |v: Value| self.func.dfg.resolve_aliases(v);
        (opcode == Opcode::Isub).then(|| (r(a), r(b)))
    }

    fn between(&self, block: Block, opcode: Opcode, [a, b]: [Value; 2]) -> Option<Interval> {
        let a = self.func.dfg.resolve_aliases(a);
        let x = self.at(block, a);
        let shifted = self.shifted_right(b)?;
        match opcode {
            Opcode::SaddOverflow => {
                let (toward, from) = self.subtracted_without_wrapping(block, shifted)?;
                (from == a).then(|| x.join(self.at(block, toward)))
            }
            Opcode::SsubOverflow if shifted == a => Some(Interval { lo: x.lo.min(0), hi: x.hi.max(0) }),
            _ => None,
        }
    }

    fn remainder(&self, block: Block, [a, masked]: [Value; 2]) -> Option<Interval> {
        let r = |v: Value| self.func.dfg.resolve_aliases(v);
        let InstructionData::Binary { opcode: Opcode::Band, args: [biased, mask] } = self.func.dfg.insts[self.defining(masked)?] else { return None };
        let mask = self.constant(mask)?;
        let modulus = -mask;
        if modulus <= 0 || modulus & (modulus - 1) != 0 {
            return None;
        }
        let InstructionData::Binary { opcode: Opcode::Iadd, args: [x, y] } = self.func.dfg.insts[self.defining(biased)?] else { return None };
        let bias = match (r(x) == r(a), r(y) == r(a)) {
            (true, _) => y,
            (_, true) => x,
            _ => return None,
        };
        let t = self.at(block, bias);
        (t.lo >= 0 && t.hi < modulus).then_some(Interval { lo: -t.hi, hi: modulus - 1 - t.lo })
    }

    fn compare_refined(&self, block: Block, cc: IntCC, a: Value, b: Value, out: &mut Vec<(Value, Interval)>) {
        if !tracked(self.func.dfg.value_type(a)) {
            return;
        }
        let (x, y) = (self.at(block, a), self.at(block, b));
        let mut both = |left: Option<Interval>, right: Option<Interval>| {
            if let Some(left) = left {
                out.push((a, left));
            }
            if let Some(right) = right {
                out.push((b, right));
            }
        };
        match cc {
            IntCC::SignedLessThan => both(Some(Interval { lo: x.lo, hi: y.hi - 1 }), Some(Interval { lo: x.lo + 1, hi: y.hi })),
            IntCC::SignedLessThanOrEqual => both(Some(Interval { lo: x.lo, hi: y.hi }), Some(Interval { lo: x.lo, hi: y.hi })),
            IntCC::SignedGreaterThan => both(Some(Interval { lo: y.lo + 1, hi: x.hi }), Some(Interval { lo: y.lo, hi: x.hi - 1 })),
            IntCC::SignedGreaterThanOrEqual => both(Some(Interval { lo: y.lo, hi: x.hi }), Some(Interval { lo: y.lo, hi: x.hi })),
            IntCC::Equal => both(Some(x.meet(y)), Some(x.meet(y))),
            IntCC::NotEqual => match (x.singleton(), y.singleton()) {
                (_, Some(k)) if x.lo == k => both(Some(Interval { lo: k + 1, hi: x.hi }), None),
                (_, Some(k)) if x.hi == k => both(Some(Interval { lo: x.lo, hi: k - 1 }), None),
                (Some(k), _) if y.lo == k => both(None, Some(Interval { lo: k + 1, hi: y.hi })),
                (Some(k), _) if y.hi == k => both(None, Some(Interval { lo: y.lo, hi: k - 1 })),
                _ => {}
            },
            IntCC::UnsignedLessThan if y.lo >= 0 => both(Some(Interval { lo: 0, hi: y.hi - 1 }), None),
            IntCC::UnsignedLessThanOrEqual if y.lo >= 0 => both(Some(Interval { lo: 0, hi: y.hi }), None),
            IntCC::UnsignedGreaterThan if x.lo >= 0 => both(None, Some(Interval { lo: 0, hi: x.hi - 1 })),
            IntCC::UnsignedGreaterThanOrEqual if x.lo >= 0 => both(None, Some(Interval { lo: 0, hi: x.hi })),
            _ => {}
        }
    }

    fn summed_without_wrapping(&self, block: Block, inst: Inst) -> Option<(Opcode, [Value; 2])> {
        let InstructionData::Binary { opcode, args } = self.func.dfg.insts[inst] else { return None };
        let ty = self.func.dfg.value_type(self.func.dfg.first_result(inst));
        match opcode {
            Opcode::Iadd if self.at(block, args[0]).plus(self.at(block, args[1])).within(ty) => Some((Opcode::Iadd, args)),
            Opcode::Isub if self.at(block, args[0]).minus(self.at(block, args[1])).within(ty) => Some((Opcode::Isub, args)),
            Opcode::SaddOverflow | Opcode::SsubOverflow => {
                let flag = self.func.dfg.inst_results(inst)[1];
                let plain = if opcode == Opcode::SaddOverflow { Opcode::Iadd } else { Opcode::Isub };
                (self.at(block, flag) == Interval::exactly(0)).then_some((plain, args))
            }
            _ => None,
        }
    }

    fn backward(&self, block: Block, v: Value, fact: Interval, out: &mut Vec<(Value, Interval)>) {
        let Some(inst) = self.defining(v) else { return };
        if self.func.dfg.inst_results(inst)[0] != self.func.dfg.resolve_aliases(v) {
            return;
        }
        let Some((opcode, [a, b])) = self.summed_without_wrapping(block, inst) else { return };
        let (x, y) = (self.at(block, a), self.at(block, b));
        match opcode {
            Opcode::Iadd => {
                out.push((a, fact.minus(y)));
                out.push((b, fact.minus(x)));
            }
            _ => {
                out.push((a, fact.plus(y)));
                out.push((b, x.minus(fact)));
            }
        }
    }

    fn branched_on(&self, block: Block, cond: Value, holds: bool) -> Interval {
        let compared = self.defining(cond).is_some_and(|inst| matches!(self.func.dfg.insts[inst], InstructionData::IntCompare { .. }));
        let x = self.at(block, cond);
        match (holds, compared) {
            (false, _) => Interval::exactly(0),
            (true, true) => Interval::exactly(1),
            (true, false) if x.lo == 0 => Interval { lo: 1, hi: x.hi },
            (true, false) if x.hi == 0 => Interval { lo: x.lo, hi: -1 },
            (true, false) => x,
        }
    }

    fn refined_by(&self, block: Block, cond: Value, holds: bool) -> Vec<(Value, Interval)> {
        let cond = self.func.dfg.resolve_aliases(cond);
        let mut direct = vec![(cond, self.branched_on(block, cond, holds))];
        let Some(inst) = self.defining(cond) else { return direct };
        match self.func.dfg.insts[inst] {
            InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond: cc } => {
                let cc = if holds { cc } else { cc.complement() };
                self.compare_refined(block, cc, a, b, &mut direct);
            }
            InstructionData::Binary { opcode: Opcode::Isub | Opcode::Bxor, args: [a, b] } => {
                let cc = if holds { IntCC::NotEqual } else { IntCC::Equal };
                self.compare_refined(block, cc, a, b, &mut direct);
            }
            InstructionData::Binary { opcode: Opcode::Band, args } if holds => {
                direct.extend(self.refined_by(block, args[0], true));
                direct.extend(self.refined_by(block, args[1], true));
            }
            InstructionData::Binary { opcode: opcode @ (Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow), args }
                if !holds && self.func.dfg.inst_results(inst)[1] == cond =>
            {
                let result = self.func.dfg.inst_results(inst)[0];
                let math = self.checked_math(block, opcode, args).expect("a checked operation");
                direct.push((result, math.meet(Interval::of_type(self.func.dfg.value_type(result)))));
            }
            _ => {}
        }
        let mut all = Vec::new();
        for &(v, fact) in &direct {
            if tracked(self.func.dfg.value_type(v)) {
                self.backward(block, v, fact, &mut all);
            }
        }
        direct.extend(all);
        direct.retain(|(v, _)| tracked(self.func.dfg.value_type(*v)));
        direct.iter().map(|&(v, fact)| (self.func.dfg.resolve_aliases(v), fact)).collect()
    }

    fn edges(&self, from: Block, inst: Inst) -> Vec<Edge> {
        let pool = &self.func.dfg.value_lists;
        match self.func.dfg.insts[inst] {
            InstructionData::Brif { arg, blocks: [taken, otherwise], .. } => vec![
                (taken.block(pool), taken.args(pool).collect(), self.refined_by(from, arg, true)),
                (otherwise.block(pool), otherwise.args(pool).collect(), self.refined_by(from, arg, false)),
            ],
            InstructionData::Jump { destination, .. } => vec![(destination.block(pool), destination.args(pool).collect(), Vec::new())],
            _ => self.func.dfg.insts[inst]
                .branch_destination(&self.func.dfg.jump_tables, &self.func.dfg.exception_tables)
                .iter()
                .map(|call| (call.block(pool), call.args(pool).collect(), Vec::new()))
                .collect(),
        }
    }

    fn arg_interval(&self, from: Block, arg: BlockArg, refined: &[(Value, Interval)]) -> Option<Interval> {
        let BlockArg::Value(v) = arg else { return None };
        let v = self.func.dfg.resolve_aliases(v);
        let mut found = self.at(from, v);
        for &(r, fact) in refined {
            if r == v {
                found = found.meet(fact);
            }
        }
        Some(found)
    }

    fn incoming(&self, block: Block) -> Vec<Option<Interval>> {
        let params = self.func.dfg.block_params(block);
        let mut joined: Vec<Option<Interval>> = vec![None; params.len()];
        let mut whole = vec![false; params.len()];
        for pred in self.cfg.pred_iter(block) {
            if !self.visited.contains(&pred.block) {
                continue;
            }
            for (to, args, refined) in self.edges(pred.block, pred.inst) {
                if to != block {
                    continue;
                }
                for (at, &arg) in args.iter().enumerate() {
                    match self.arg_interval(pred.block, arg, &refined) {
                        Some(found) => joined[at] = Some(joined[at].map_or(found, |j| j.join(found))),
                        None => whole[at] = true,
                    }
                }
            }
        }
        joined.into_iter().zip(whole).map(|(j, w)| if w { None } else { j }).collect()
    }

    fn entered_by(&self, block: Block) -> Option<Vec<(Value, Interval)>> {
        let mut preds = self.cfg.pred_iter(block);
        let only = preds.next()?;
        if preds.next().is_some() {
            return None;
        }
        let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = self.func.dfg.insts[only.inst] else { return None };
        let pool = &self.func.dfg.value_lists;
        match (taken.block(pool) == block, otherwise.block(pool) == block) {
            (true, false) => Some(self.refined_by(only.block, arg, true)),
            (false, true) => Some(self.refined_by(only.block, arg, false)),
            _ => None,
        }
    }

    fn visit(&mut self, block: Block, raised: &mut HashMap<Value, usize>, narrow: bool) -> Visited {
        let mut changed = false;
        let params: Vec<Value> = self.func.dfg.block_params(block).to_vec();
        let entry = Some(block) == self.func.layout.entry_block();
        let incoming = if entry { vec![None; params.len()] } else { self.incoming(block) };
        for (&param, found) in params.iter().zip(incoming) {
            let ty = self.func.dfg.value_type(param);
            if !tracked(ty) {
                continue;
            }
            let found = found.unwrap_or_else(|| Interval::of_type(ty));
            let old = self.params.get(&param).copied();
            let rises = raised.get(&param).copied().unwrap_or(0);
            let new = match old {
                Some(_) if narrow => found,
                Some(old) if rises >= WIDEN_AFTER && old != found => self.widened(old, found, ty, rises == WIDEN_AFTER),
                Some(old) => old.join(found),
                None => found,
            };
            if old != Some(new) {
                changed = true;
                *raised.entry(param).or_default() += 1;
                self.params.insert(param, new);
            }
        }
        let first = self.visited.insert(block);
        let own = self.entered_by(block).unwrap_or_default();
        let moved = self.enter(block, own);
        changed |= first || !moved.is_empty();
        for inst in self.func.layout.block_insts(block) {
            let found = self.transfer(block, inst);
            for (&result, found) in self.func.dfg.inst_results(inst).iter().zip(found) {
                if tracked(self.func.dfg.value_type(result)) && self.results.insert(result, found) != Some(found) {
                    changed = true;
                }
            }
        }
        Visited { changed, moved }
    }

    fn sweep(&mut self, raised: &mut HashMap<Value, usize>, narrow: bool) -> bool {
        let mut changed = false;
        for at in 0..self.order.len() {
            changed |= self.visit(self.order[at], raised, narrow).changed;
        }
        changed
    }

    fn links(&self) -> Links {
        let placed = |block: Block| self.place.get(&block).copied();
        let mut defined_in: HashMap<Value, usize> = HashMap::default();
        for (at, &block) in self.order.iter().enumerate() {
            for &param in self.func.dfg.block_params(block) {
                defined_in.insert(param, at);
            }
            for inst in self.func.layout.block_insts(block) {
                for &result in self.func.dfg.inst_results(inst) {
                    defined_in.insert(result, at);
                }
            }
        }
        let mut downstream: Vec<std::collections::BTreeSet<usize>> = vec![Default::default(); self.order.len()];
        let mut readers: HashMap<Value, std::collections::BTreeSet<usize>> = HashMap::default();
        let mut successors = Vec::with_capacity(self.order.len());
        for (at, &block) in self.order.iter().enumerate() {
            let next: Vec<usize> = self.cfg.succ_iter(block).filter_map(placed).collect();
            downstream[at].extend(&next);
            for inst in self.func.layout.block_insts(block) {
                for read in self.func.dfg.inst_values(inst) {
                    let read = self.func.dfg.resolve_aliases(read);
                    readers.entry(read).or_default().insert(at);
                    let Some(&from) = defined_in.get(&read) else { continue };
                    downstream[from].insert(at);
                    downstream[from].extend(&next);
                }
            }
            successors.push(next);
        }
        Links {
            downstream: downstream.into_iter().map(|set| set.into_iter().collect()).collect(),
            readers: readers.into_iter().map(|(v, set)| (v, set.into_iter().collect())).collect(),
            successors,
        }
    }

    fn solve(&mut self) -> bool {
        let Links { downstream, readers, successors } = self.links();
        let has_loop = successors.iter().enumerate().any(|(at, next)| next.iter().any(|&to| to <= at));
        let mut raised = HashMap::default();
        let mut pending: std::collections::BTreeSet<usize> = (0..self.order.len()).collect();
        let mut visits = 0;
        let most = VISITS_PER_BLOCK * self.order.len();
        loop {
            while let Some(at) = pending.pop_first() {
                visits += 1;
                if visits > most {
                    return false;
                }
                let block = self.order[at];
                let visited = self.visit(block, &mut raised, false);
                if visited.changed {
                    pending.extend(&downstream[at]);
                }
                for v in visited.moved {
                    for &reader in readers.get(&v).into_iter().flatten() {
                        if self.domtree.block_dominates(block, self.order[reader]) {
                            pending.insert(reader);
                            pending.extend(&successors[reader]);
                        }
                    }
                }
            }
            if !has_loop {
                return true;
            }
            if !self.sweep(&mut raised, false) {
                break;
            }
            pending.extend(0..self.order.len());
        }
        for _ in 0..NARROWINGS {
            if !self.sweep(&mut raised, true) {
                break;
            }
        }
        true
    }

    fn decided_compare(&self, block: Block, inst: Inst) -> Option<bool> {
        let InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond } = self.func.dfg.insts[inst] else { return None };
        if !tracked(self.func.dfg.value_type(a)) {
            return None;
        }
        if self.product_fits(block, a, b) {
            return match cond {
                IntCC::NotEqual => Some(false),
                IntCC::Equal => Some(true),
                _ => None,
            };
        }
        let (x, y) = (self.at(block, a), self.at(block, b));
        let unsigned = |i: Interval| i.lo >= 0;
        match cond {
            IntCC::SignedLessThan if x.hi < y.lo => Some(true),
            IntCC::SignedLessThan if x.lo >= y.hi => Some(false),
            IntCC::SignedLessThanOrEqual if x.hi <= y.lo => Some(true),
            IntCC::SignedLessThanOrEqual if x.lo > y.hi => Some(false),
            IntCC::SignedGreaterThan if x.lo > y.hi => Some(true),
            IntCC::SignedGreaterThan if x.hi <= y.lo => Some(false),
            IntCC::SignedGreaterThanOrEqual if x.lo >= y.hi => Some(true),
            IntCC::SignedGreaterThanOrEqual if x.hi < y.lo => Some(false),
            IntCC::Equal if x.hi < y.lo || x.lo > y.hi => Some(false),
            IntCC::NotEqual if x.hi < y.lo || x.lo > y.hi => Some(true),
            IntCC::UnsignedLessThan if unsigned(x) && unsigned(y) && x.hi < y.lo => Some(true),
            IntCC::UnsignedLessThan if unsigned(x) && unsigned(y) && x.lo >= y.hi => Some(false),
            IntCC::UnsignedGreaterThan if unsigned(x) && unsigned(y) && x.lo > y.hi => Some(true),
            IntCC::UnsignedGreaterThan if unsigned(x) && unsigned(y) && x.hi <= y.lo => Some(false),
            _ => None,
        }
    }

    fn product_fits(&self, block: Block, a: Value, b: Value) -> bool {
        let high_and_sign = |high: Value, sign: Value| -> Option<(Value, Value)> {
            let InstructionData::Binary { opcode: Opcode::Smulhi, args: high_args } = self.func.dfg.insts[self.defining(high)?] else { return None };
            let InstructionData::Binary { opcode: Opcode::Sshr, args: [low, by] } = self.func.dfg.insts[self.defining(sign)?] else { return None };
            if self.constant(by) != Some(63) {
                return None;
            }
            let InstructionData::Binary { opcode: Opcode::Imul, args: low_args } = self.func.dfg.insts[self.defining(low)?] else { return None };
            let same = |p: [Value; 2], q: [Value; 2]| {
                let r = |v: Value| self.func.dfg.resolve_aliases(v);
                (r(p[0]), r(p[1])) == (r(q[0]), r(q[1])) || (r(p[0]), r(p[1])) == (r(q[1]), r(q[0]))
            };
            same(high_args, low_args).then_some((high_args[0], high_args[1]))
        };
        match high_and_sign(a, b).or_else(|| high_and_sign(b, a)) {
            Some((x, y)) => self.at(block, x).times(self.at(block, y)).within(types::I64),
            None => false,
        }
    }
}

fn plain_of(opcode: Opcode) -> Opcode {
    match opcode {
        Opcode::SaddOverflow | Opcode::UaddOverflow => Opcode::Iadd,
        Opcode::SsubOverflow | Opcode::UsubOverflow => Opcode::Isub,
        _ => Opcode::Imul,
    }
}

enum Proved {
    Constant(Inst, bool),
    Unchecked(Inst, Opcode),
    Same(Inst, Value),
}

fn round_trip(solver: &Solver<'_>, block: Block, opcode: Opcode, arg: Value) -> Option<Value> {
    let func = solver.func;
    let InstructionData::Unary { opcode: Opcode::Ireduce, arg: wide } = func.dfg.insts[solver.defining(arg)?] else { return None };
    let narrow = func.dfg.value_type(arg);
    if !tracked(func.dfg.value_type(wide)) {
        return None;
    }
    let kept = solver.at(block, wide);
    let fits = match opcode {
        Opcode::Sextend => kept.within(narrow),
        _ => kept.lo >= 0 && kept.hi < (1i128 << narrow.bits()),
    };
    fits.then(|| func.dfg.resolve_aliases(wide))
}

fn proved(solver: &Solver<'_>) -> Vec<Proved> {
    let func = solver.func;
    let mut found = Vec::new();
    for &block in &solver.order {
        for inst in func.layout.block_insts(block) {
            match func.dfg.insts[inst] {
                InstructionData::IntCompare { .. } => {
                    if let Some(outcome) = solver.decided_compare(block, inst) {
                        found.push(Proved::Constant(inst, outcome));
                    }
                }
                InstructionData::Binary { opcode: opcode @ (Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow), args } => {
                    let ty = func.dfg.value_type(func.dfg.first_result(inst));
                    let fits = solver.between(block, opcode, args).is_some() || solver.checked_math(block, opcode, args).expect("a checked operation").within(ty);
                    if tracked(ty) && fits {
                        found.push(Proved::Unchecked(inst, plain_of(opcode)));
                    }
                }
                InstructionData::Unary { opcode: opcode @ (Opcode::Sextend | Opcode::Uextend), arg } => {
                    let result = func.dfg.first_result(inst);
                    if let Some(wide) = round_trip(solver, block, opcode, arg).filter(|&wide| func.dfg.value_type(wide) == func.dfg.value_type(result)) {
                        found.push(Proved::Same(inst, wide));
                    }
                }
                InstructionData::Binary { opcode: opcode @ (Opcode::UaddOverflow | Opcode::UsubOverflow | Opcode::UmulOverflow), args } => {
                    let ty = func.dfg.value_type(func.dfg.first_result(inst));
                    if ty == types::I64 && solver.unsigned_fits(block, opcode, args) {
                        found.push(Proved::Unchecked(inst, plain_of(opcode)));
                    }
                }
                _ => {}
            }
        }
    }
    found
}

fn rewrite(func: &mut Function, proof: Proved) {
    let inst = match proof {
        Proved::Constant(inst, _) | Proved::Unchecked(inst, _) => inst,
        Proved::Same(inst, value) => {
            let result = func.dfg.first_result(inst);
            func.dfg.detach_inst_results(inst);
            func.dfg.change_to_alias(result, value);
            func.layout.remove_inst(inst);
            return;
        }
    };
    let old: Vec<Value> = func.dfg.inst_results(inst).to_vec();
    let mut pos = FuncCursor::new(func).at_inst(inst);
    let new = match proof {
        Proved::Constant(_, outcome) => vec![pos.ins().iconst(types::I8, i64::from(outcome))],
        Proved::Same(..) => unreachable!("a value proved the same is aliased above"),
        Proved::Unchecked(_, opcode) => {
            let InstructionData::Binary { args, .. } = pos.func.dfg.insts[inst] else { unreachable!("a checked operation is binary") };
            let value = match opcode {
                Opcode::Iadd => pos.ins().iadd(args[0], args[1]),
                Opcode::Isub => pos.ins().isub(args[0], args[1]),
                _ => pos.ins().imul(args[0], args[1]),
            };
            vec![value, pos.ins().iconst(types::I8, 0)]
        }
    };
    func.dfg.detach_inst_results(inst);
    for (dest, src) in old.into_iter().zip(new) {
        func.dfg.change_to_alias(dest, src);
    }
    func.layout.remove_inst(inst);
}

fn settle_constant_branches(func: &mut Function) -> usize {
    let mut settled = 0;
    let blocks: Vec<Block> = func.layout.blocks().collect();
    for block in blocks {
        let Some(last) = func.layout.last_inst(block) else { continue };
        let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { continue };
        let ValueDef::Result(def, _) = func.dfg.value_def(func.dfg.resolve_aliases(arg)) else { continue };
        let InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } = func.dfg.insts[def] else { continue };
        let destination = if imm.bits() != 0 { taken } else { otherwise };
        func.dfg.insts[last] = InstructionData::Jump { opcode: Opcode::Jump, destination };
        settled += 1;
    }
    settled
}

fn loops_kept_together(func: &Function, cfg: &ControlFlowGraph, domtree: &DominatorTree) -> Vec<Block> {
    let mut loops = LoopAnalysis::new();
    loops.compute(func, cfg, domtree);
    let exits_last = |block: Block| -> Vec<Block> {
        let (inside, outside): (Vec<Block>, Vec<Block>) = cfg
            .succ_iter(block)
            .partition(|&next| loops.innermost_loop(block).is_some_and(|lp| loops.is_in_loop(next, lp)));
        inside.into_iter().chain(outside).collect()
    };
    let Some(entry) = func.layout.entry_block() else { return Vec::new() };
    let mut seen = std::collections::HashSet::from([entry]);
    let mut finished = Vec::new();
    let mut stack = vec![(entry, exits_last(entry))];
    while let Some((block, next)) = stack.last_mut() {
        match next.pop() {
            Some(next) if seen.insert(next) => {
                let after = exits_last(next);
                stack.push((next, after));
            }
            Some(_) => {}
            None => {
                finished.push(*block);
                stack.pop();
            }
        }
    }
    finished.reverse();
    finished
}

fn solved<R>(func: &Function, read: impl FnOnce(&Solver<'_>) -> R) -> Option<R> {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let order = loops_kept_together(func, &cfg, &domtree);
    let place = order.iter().enumerate().map(|(at, &block)| (block, at)).collect();
    let mut solver = Solver {
        func,
        cfg: &cfg,
        domtree: &domtree,
        order,
        place,
        results: HashMap::default(),
        params: HashMap::default(),
        visited: Default::default(),
        entered: HashMap::default(),
        refined: HashMap::default(),
        thresholds: compared_constants(func),
    };
    solver.solve().then(|| read(&solver))
}

pub(crate) fn never_negative(func: &Function, values: &[(Block, Value)]) -> bool {
    solved(func, |solver| values.iter().all(|&(block, value)| solver.at(block, value).lo >= 0)).unwrap_or(false)
}

pub fn prove_ranges(func: &mut Function) -> usize {
    let proofs = solved(func, proved).unwrap_or_default();
    let count = proofs.len();
    for proof in proofs {
        rewrite(func, proof);
    }
    count + settle_constant_branches(func)
}

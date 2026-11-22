use cranelift_codegen::FxHashMap;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Offset32;
use cranelift_codegen::ir::pcc::{ArrayLayout, Counted, Elements, Fact};
use cranelift_codegen::ir::{
    types, Inst, InstructionData, MemFlags, MemoryType, MemoryTypeData, Opcode, StackSlot, Type, Value, ValueDef,
};

use crate::condition::{defined_by, Atom};
use crate::differences::Node;
use crate::state::{Place, Points, State, Stored, EXACT_FLOAT};
use crate::{Bytes, Callee, Callees, Param, Refusal, Rule, STATUS};

pub struct Checker<'f, 'c> {
    pub state: State<'f>,
    pub callees: &'c dyn Callees,
    pub pending: Vec<Pending>,
    pub settling: Vec<Value>,
    pub unfilled: Vec<Stored>,
    pub statuses: Vec<(Value, Vec<Stored>)>,
    pub vouched: Vec<(Value, i64)>,
}

#[derive(Clone, Debug)]
pub struct Pending {
    pub flag: Value,
    pub result: Value,
    pub fact: Fact,
    pub arguments: Vec<Value>,
    pub lengths: Vec<Option<u32>>,
}

fn node(value: Value) -> Node {
    Node::Value(value.as_u32())
}

fn float(value: Value) -> Node {
    Node::Float(value.as_u32())
}

fn type_range(ty: Type) -> (i128, i128) {
    if ty.is_float() {
        return (-i128::from(EXACT_FLOAT), i128::from(EXACT_FLOAT));
    }
    match ty.bits() {
        bits @ 1..=64 if ty.is_int() => (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1),
        _ => (i128::from(i64::MIN), i128::from(i64::MAX)),
    }
}

impl<'f> Checker<'f, '_> {
    pub fn refuse(&self, rule: Rule, inst: Inst, why: impl Into<String>) -> Refusal {
        Refusal { rule, at: self.state.func.dfg.display_inst(inst).to_string(), why: why.into() }
    }

    fn resolve(&self, value: Value) -> Value {
        self.state.func.dfg.resolve_aliases(value)
    }

    fn ty(&self, value: Value) -> Type {
        self.state.func.dfg.value_type(value)
    }

    pub fn least(&self, value: Value) -> Option<i64> {
        self.state.least(node(self.resolve(value)))
    }

    pub fn most(&self, value: Value) -> Option<i64> {
        self.state.most(node(self.resolve(value)))
    }

    pub fn holds(&mut self, x: Node, y: Node, c: i64) -> bool {
        if self.state.holds(x, y, c) {
            return true;
        }
        let mut derived = false;
        for at in [x, y] {
            derived |= self.derive(at);
        }
        derived && self.state.holds(x, y, c)
    }

    pub fn confirmed(&mut self, x: Node, y: Node, c: i64) -> bool {
        if self.state.differences.holds_within(x, y, c, crate::state::NEARBY) {
            return true;
        }
        let mut derived = false;
        for at in [x, y] {
            derived |= self.derive(at);
        }
        (derived && self.state.differences.holds_within(x, y, c, crate::state::NEARBY)) || self.state.differences.holds_within(x, y, c, crate::state::NEARBY * 4)
    }

    fn derive(&mut self, at: Node) -> bool {
        if let Node::Value(_) = at {
            self.settle_partners(at, at, None);
        }
        let sums: Vec<(Node, Node, Node, bool)> = self
            .state
            .sums
            .iter()
            .filter(|&&(value, a, b, _)| node(value) == at || a == at || b == at)
            .map(|&(value, a, b, subtracted)| (node(value), a, b, subtracted))
            .collect();
        for &(out, a, b, subtracted) in &sums {
            for part in [a, b] {
                self.refresh_product(part);
            }
            self.state.exact_sum(out, a, b, subtracted);
        }
        if let Node::Sum(_) = at {
            self.state.refresh_sum(at);
            self.relate(at);
            return true;
        }
        if !sums.is_empty() {
            self.relate(at);
        }
        !sums.is_empty()
    }

    pub fn refresh_sums_of(&mut self, value: Value) {
        let at = node(self.resolve(value));
        let sums: Vec<(Node, Node, bool)> = self.state.sums.iter().filter(|&&(out, ..)| node(out) == at).map(|&(_, a, b, subtracted)| (a, b, subtracted)).collect();
        for (a, b, subtracted) in sums {
            if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                eprintln!("DEBUG refresh {at:?} = {a:?} {} {b:?}: {:?} {:?}", if subtracted { "-" } else { "+" }, self.state.most(b), self.state.tightest(at, a));
            }
            self.state.exact_sum(at, a, b, subtracted);
        }
    }

    fn refresh_product(&mut self, at: Node) {
        let Node::Value(v) = at else { return };
        let found = self.state.products.iter().find(|&&(out, ..)| out.as_u32() == v).copied();
        if let Some((out, a, b)) = found {
            self.product_bounds(out, a, b);
        }
    }

    fn product_bounds(&mut self, out: Value, a: Value, b: Value) {
        if self.state.constant(a) == Some(0) || self.state.constant(b) == Some(0) {
            self.state.equate(node(out), Node::Zero, 0);
            return;
        }
        let corners = [(self.least(a), self.least(b)), (self.least(a), self.most(b)), (self.most(a), self.least(b)), (self.most(a), self.most(b))];
        let products: Option<Vec<i128>> = corners.iter().map(|&(x, y)| Some(i128::from(x?) * i128::from(y?))).collect();
        if let Some(products) = products {
            let least = products.iter().copied().min().expect("four corners");
            let most = products.iter().copied().max().expect("four corners");
            if let (Ok(least), Ok(most)) = (i64::try_from(least), i64::try_from(most)) {
                self.state.bound(Node::Zero, node(out), least.checked_neg().unwrap_or(i64::MAX));
                self.state.bound(node(out), Node::Zero, most);
            }
        }
        let floors = [self.least(a), self.least(b)];
        if floors.iter().all(|f| f.is_some_and(|f| f >= 0)) {
            self.state.bound(Node::Zero, node(out), 0);
        }
    }

    pub fn define(&mut self, inst: Inst) -> Result<(), Refusal> {
        let func = self.state.func;
        let data = func.dfg.insts[inst];
        let results: Vec<Value> = func.dfg.inst_results(inst).to_vec();
        let out = results.first().copied();
        match data {
            InstructionData::UnaryImm { opcode: Opcode::Iconst, .. } => {
                let out = out.expect("iconst has a result");
                let value = self.state.constant(out).expect("an iconst has its value");
                self.state.equate(node(out), Node::Zero, value);
                self.state.set_exact(out);
            }
            InstructionData::UnaryIeee64 { opcode: Opcode::F64const, imm } => {
                let out = out.expect("f64const has a result");
                let bits = imm.bits();
                if !f64::from_bits(bits).is_nan() {
                    let constant = self.state.float_constant(bits);
                    self.state.equate(float(out), constant, 0);
                }
                let value = f64::from_bits(bits);
                if value.fract() == 0.0 {
                    self.state.set_whole(out);
                    if value.abs() <= EXACT_FLOAT as f64 {
                        self.state.equate(node(out), Node::Zero, value as i64);
                        self.state.set_exact(out);
                    }
                }
            }
            InstructionData::UnaryIeee32 { opcode: Opcode::F32const, .. } => {}
            InstructionData::Binary { opcode, args: [a, b] } => self.binary(inst, opcode, out.expect("a binary operation has a result"), a, b)?,
            InstructionData::Unary { opcode, arg } => self.unary(inst, opcode, out, arg)?,
            InstructionData::Ternary { opcode: Opcode::Select, args: [c, a, b] } => self.select(out.expect("select has a result"), c, a, b),
            InstructionData::Ternary { opcode: Opcode::Fma, .. } => {}
            InstructionData::IntCompare { .. } | InstructionData::FloatCompare { .. } => {
                let out = out.expect("a compare has a result");
                self.state.bound(node(out), Node::Zero, 1);
                self.state.bound(Node::Zero, node(out), 0);
            }
            InstructionData::Load { opcode, arg, flags, offset } => self.load(inst, opcode, out.expect("a load has a result"), arg, flags, offset)?,
            InstructionData::Store { opcode, args: [value, address], flags, offset } => self.store(inst, opcode, value, address, flags, offset)?,
            InstructionData::StackAddr { stack_slot, offset, .. } => self.stack_address(inst, out.expect("stack_addr has a result"), stack_slot, offset)?,
            InstructionData::UnaryGlobalValue { opcode: Opcode::SymbolValue, global_value } => {
                let out = out.expect("symbol_value has a result");
                match &func.global_value_facts[global_value] {
                    Some(Fact::Mem { ty, min_offset, max_offset, nullable }) => self.state.set_points(
                        out,
                        Some(Points::Mem { ty: *ty, low: *min_offset as i64, high: *max_offset as i64, nullable: *nullable }),
                    ),
                    Some(_) => return Err(self.refuse(Rule::R5, inst, "a global value states a fact that is not a memory type")),
                    None => {}
                }
            }
            InstructionData::Call { func_ref, args, .. } => {
                let arguments: Vec<Value> = args.as_slice(&func.dfg.value_lists).to_vec();
                self.call(inst, func_ref, &arguments, &results)?;
            }
            InstructionData::CallIndirect { sig_ref, args, .. } => {
                let values: Vec<Value> = args.as_slice(&func.dfg.value_lists).to_vec();
                self.indirect(inst, sig_ref, &values)?;
            }
            InstructionData::NullAry { opcode: Opcode::GetStackPointer | Opcode::Nop | Opcode::Fence | Opcode::Debugtrap } => {}
            InstructionData::Trap { .. } | InstructionData::CondTrap { .. } => return Err(self.refuse(Rule::R36, inst, "a trap")),
            InstructionData::Jump { .. } | InstructionData::Brif { .. } | InstructionData::MultiAry { opcode: Opcode::Return, .. } => {}
            _ => match data.opcode() {
                Opcode::Iconcat | Opcode::Isplit | Opcode::Bitcast => {}
                opcode if opcode.can_load() || opcode.can_store() || opcode.can_trap() => {
                    return Err(self.refuse(Rule::Unruled, inst, "an instruction no rule covers"));
                }
                _ => {}
            },
        }
        for &result in &results {
            self.state.define(result);
        }
        self.claims(inst, &results)
    }

    fn claims(&mut self, inst: Inst, results: &[Value]) -> Result<(), Refusal> {
        for &result in results {
            let Some(fact) = self.state.stated_fact(result).cloned() else { continue };
            if !self.meets(result, &fact) {
                return Err(self.refuse(Rule::R5, inst, format!("the claim {fact} on {result} does not follow")));
            }
        }
        Ok(())
    }

    fn binary(&mut self, inst: Inst, opcode: Opcode, out: Value, a: Value, b: Value) -> Result<(), Refusal> {
        let (a, b) = (self.resolve(a), self.resolve(b));
        if matches!(opcode, Opcode::Iadd | Opcode::Isub | Opcode::SaddOverflow | Opcode::SsubOverflow) {
            self.state.adds.push(out);
        }
        if matches!(opcode, Opcode::Fadd | Opcode::Fsub | Opcode::Fmul | Opcode::Fdiv | Opcode::Fmin | Opcode::Fmax | Opcode::Iadd | Opcode::Isub | Opcode::Imul | Opcode::Ishl | Opcode::Band | Opcode::Smin | Opcode::Smax) {
            self.repeated(opcode, out, a, b);
        }
        match opcode {
            Opcode::Iadd => self.add(out, a, b, false),
            Opcode::Isub => self.add(out, a, b, true),
            Opcode::Imul => self.multiply(out, a, b),
            Opcode::Ishl => self.shift_left(out, a, b),
            Opcode::Ushr | Opcode::Sshr => self.shift_right(out, a, b, opcode == Opcode::Sshr),
            Opcode::Band => self.mask(out, a, b),
            Opcode::Urem | Opcode::Srem | Opcode::Udiv | Opcode::Sdiv => self.divide(inst, opcode, out, a, b)?,
            Opcode::Smin | Opcode::Smax => self.choose(out, a, b, opcode == Opcode::Smin),
            Opcode::Fadd | Opcode::Fsub | Opcode::Fmul | Opcode::Fdiv if self.folded(out, opcode, a, b) => {}
            Opcode::Fadd => {
                self.float_sum(out, a, b, false);
                self.add(out, a, b, false);
            }
            Opcode::Fsub => {
                self.float_sum(out, a, b, true);
                self.add(out, a, b, true);
            }
            Opcode::Fmul => {
                if self.state.whole(a) && self.state.whole(b) {
                    self.state.set_whole(out);
                }
                self.multiply(out, a, b);
            }
            Opcode::Fmin | Opcode::Fmax => {
                let lesser = opcode == Opcode::Fmin;
                for operand in [a, b] {
                    match lesser {
                        true => self.state.bound(float(out), float(operand), 0),
                        false => self.state.bound(float(operand), float(out), 0),
                    }
                }
                if self.state.whole(a) && self.state.whole(b) {
                    self.state.set_whole(out);
                }
                self.choose(out, a, b, lesser);
            }
            Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::UaddOverflow | Opcode::UsubOverflow | Opcode::SmulOverflow | Opcode::UmulOverflow => {}
            Opcode::Smulhi | Opcode::Umulhi | Opcode::Bor | Opcode::Bxor | Opcode::Fdiv | Opcode::Fcopysign | Opcode::Iconcat => {}
            Opcode::Rotl | Opcode::Rotr | Opcode::Umin | Opcode::Umax => {}
            _ => return Err(self.refuse(Rule::Unruled, inst, "an operation no rule covers")),
        }
        Ok(())
    }

    fn unary(&mut self, inst: Inst, opcode: Opcode, out: Option<Value>, arg: Value) -> Result<(), Refusal> {
        let arg = self.resolve(arg);
        let Some(out) = out else { return Ok(()) };
        match opcode {
            Opcode::Sextend => {
                if self.valid(arg) {
                    self.state.equate(node(out), node(arg), 0);
                    self.state.set_exact(out);
                }
            }
            Opcode::Uextend => {
                let bits = self.ty(arg).bits();
                if self.valid(arg) && self.least(arg).is_some_and(|least| least >= 0) {
                    self.state.equate(node(out), node(arg), 0);
                } else if bits < 64 {
                    self.state.bound(Node::Zero, node(out), 0);
                    self.state.bound(node(out), Node::Zero, ((1i128 << bits) - 1) as i64);
                }
                self.state.set_exact(out);
            }
            Opcode::Ireduce => {
                let (low, high) = type_range(self.ty(out));
                let fits = self.least(arg).is_some_and(|l| i128::from(l) >= low) && self.most(arg).is_some_and(|m| i128::from(m) <= high);
                if self.valid(arg) && fits {
                    self.state.equate(node(out), node(arg), 0);
                    self.state.set_exact(out);
                }
            }
            Opcode::Ineg => {
                if self.valid(arg) && self.least(arg).is_some_and(|l| l > i64::MIN) {
                    if let Some(most) = self.most(arg) {
                        self.state.bound(Node::Zero, node(out), most);
                    }
                    if let Some(least) = self.least(arg) {
                        self.state.bound(node(out), Node::Zero, -least);
                    }
                    self.state.set_exact(out);
                }
            }
            Opcode::Iabs => {
                if self.valid(arg) && self.least(arg).is_some_and(|l| l > i64::MIN) {
                    self.state.bound(Node::Zero, node(out), 0);
                    let widest = [self.least(arg).map(|l| -l), self.most(arg)].into_iter().collect::<Option<Vec<i64>>>().and_then(|both| both.into_iter().max());
                    if let Some(widest) = widest {
                        self.state.bound(node(out), Node::Zero, widest);
                    }
                    self.state.set_exact(out);
                }
            }
            Opcode::Clz | Opcode::Ctz | Opcode::Popcnt => {
                self.state.bound(Node::Zero, node(out), 0);
                self.state.bound(node(out), Node::Zero, i64::from(self.ty(arg).bits()));
                self.state.set_exact(out);
            }
            Opcode::FcvtFromSint => self.converted_from(out, arg),
            Opcode::FcvtToSintSat => self.truncated_to(out, arg),
            Opcode::FcvtToSint | Opcode::FcvtToUint => return Err(self.refuse(Rule::R36, inst, "a trapping conversion")),
            Opcode::Floor | Opcode::Ceil | Opcode::Trunc | Opcode::Nearest => {
                self.state.set_whole(out);
                self.rounded_floats(out, arg, opcode);
                match self.settled(arg) {
                    true => {
                        self.state.equate(node(out), node(arg), 0);
                        self.state.set_exact(out);
                    }
                    false => self.rounded(out, arg),
                }
            }
            Opcode::Fneg | Opcode::Fabs => {
                if self.state.whole(arg) {
                    self.state.set_whole(out);
                }
                if self.settled(arg) {
                    let (least, most) = (self.least(arg), self.most(arg));
                    match opcode {
                        Opcode::Fneg => {
                            if let Some(most) = most {
                                self.state.bound(Node::Zero, node(out), most);
                            }
                            if let Some(least) = least {
                                self.state.bound(node(out), Node::Zero, -least);
                            }
                        }
                        _ => {
                            self.state.bound(Node::Zero, node(out), 0);
                            if let (Some(least), Some(most)) = (least, most) {
                                self.state.bound(node(out), Node::Zero, most.max(-least));
                            }
                        }
                    }
                    if least.is_some() && most.is_some() {
                        self.state.set_exact(out);
                    }
                }
            }
            Opcode::Sqrt | Opcode::Bitcast | Opcode::Bnot | Opcode::Bswap | Opcode::Bitrev | Opcode::FcvtFromUint | Opcode::Fpromote | Opcode::Fdemote | Opcode::FcvtToUintSat | Opcode::Cls | Opcode::Bmask => {}
            _ => return Err(self.refuse(Rule::Unruled, inst, "an operation no rule covers")),
        }
        Ok(())
    }

    pub fn valid(&mut self, value: Value) -> bool {
        let value = self.resolve(value);
        self.ty(value).is_int() || self.settled(value)
    }

    pub fn settled(&mut self, value: Value) -> bool {
        self.settle(value, 6)
    }

    fn settle(&mut self, value: Value, depth: u32) -> bool {
        let value = self.resolve(value);
        if self.state.exact(value) {
            if let Some(inner) = self.identity_of(value)
                && depth > 0
                && !self.settling.contains(&inner)
            {
                self.settle(inner, depth - 1);
            }
            return true;
        }
        if self.settling.contains(&value) || self.settling.len() > 24 {
            return false;
        }
        self.settling.push(value);
        let settled = self.settle_definition(value, depth);
        self.settling.pop();
        if settled {
            self.revive(value);
        }
        settled
    }

    fn identity_of(&self, value: Value) -> Option<Value> {
        match defined_by(self.state.func, value)? {
            InstructionData::Binary { opcode: Opcode::Imul, args: [x, m] } if self.state.constant(*m) == Some(1) => Some(self.resolve(*x)),
            InstructionData::Binary { opcode: Opcode::Imul, args: [m, x] } if self.state.constant(*m) == Some(1) => Some(self.resolve(*x)),
            _ => None,
        }
    }

    fn revive(&mut self, value: Value) {
        let waiting: Vec<Atom> = self
            .state
            .deferred
            .iter()
            .copied()
            .filter(|atom| matches!(atom, Atom::Int { lhs, rhs, .. } if *lhs == value || *rhs == value))
            .collect();
        for atom in waiting {
            if let Atom::Int { lhs, rhs, .. } = atom
                && self.state.exact(lhs)
                && self.state.exact(rhs)
            {
                self.apply(atom);
            }
        }
    }

    fn settle_definition(&mut self, value: Value, depth: u32) -> bool {
        if depth == 0 || self.state.points(value).is_some() || !self.state.defined(value.as_u32()) {
            return false;
        }
        let func = self.state.func;
        let ValueDef::Result(inst, 0) = func.dfg.value_def(value) else { return false };
        match func.dfg.insts[inst] {
            InstructionData::Binary { opcode: opcode @ (Opcode::Fadd | Opcode::Fsub | Opcode::Fmul | Opcode::Fmin | Opcode::Fmax), args: [a, b] } => {
                let first = self.settle(a, depth - 1);
                let second = self.settle(b, depth - 1);
                if !(first && second) {
                    return false;
                }
                let _ = self.binary(inst, opcode, value, a, b);
                self.state.exact(value)
            }
            InstructionData::Unary { opcode: opcode @ (Opcode::FcvtFromSint | Opcode::FcvtToSintSat | Opcode::Floor | Opcode::Ceil | Opcode::Trunc | Opcode::Nearest), arg } => {
                if !self.settle(arg, depth - 1) && !matches!(opcode, Opcode::Floor | Opcode::Ceil | Opcode::Trunc | Opcode::Nearest) {
                    return false;
                }
                let _ = self.unary(inst, opcode, Some(value), arg);
                self.state.exact(value)
            }
            InstructionData::Binary { opcode: opcode @ (Opcode::Iadd | Opcode::Isub | Opcode::Imul | Opcode::Ishl), args: [a, b] } => {
                let first = self.settle(a, depth - 1) || self.valid(a);
                let second = self.settle(b, depth - 1) || self.valid(b);
                if !(first && second) {
                    return false;
                }
                match opcode {
                    Opcode::Iadd => self.add(value, a, b, false),
                    Opcode::Isub => self.add(value, a, b, true),
                    Opcode::Imul => self.multiply(value, a, b),
                    _ => self.shift_left(value, a, b),
                }
                self.state.exact(value)
            }
            InstructionData::Binary { opcode: opcode @ (Opcode::SaddOverflow | Opcode::SsubOverflow), args: [a, b] } => {
                let flag = func.dfg.inst_results(inst)[1];
                if !self.state.no_overflow.contains(&flag) || !self.settle(a, depth - 1) || !self.settle(b, depth - 1) {
                    return false;
                }
                self.register_sum(value, a, b, opcode == Opcode::SsubOverflow);
                true
            }
            InstructionData::Unary { opcode: opcode @ (Opcode::Sextend | Opcode::Ireduce | Opcode::Ineg), arg } => {
                if !self.settle(arg, depth - 1) {
                    return false;
                }
                let _ = self.unary(inst, opcode, Some(value), arg);
                self.state.exact(value)
            }
            _ => false,
        }
    }

    fn exactly_add(&self, a: Value, b: Value, subtracted: bool, ty: Type) -> bool {
        if ty.is_float() && (!self.state.exact(a) || !self.state.exact(b)) {
            return false;
        }
        let (low, high) = type_range(ty);
        let (a, b) = (self.resolve(a), self.resolve(b));
        let (lb, mb) = match subtracted {
            false => (self.least(b), self.most(b)),
            true => (self.most(b).and_then(i64::checked_neg), self.least(b).and_then(i64::checked_neg)),
        };
        let wide = ty == types::I64;
        let above = |first: Value, most: Option<i64>, other_most: Option<i64>| -> bool {
            let absolute = match (other_most, most) {
                (Some(x), Some(y)) => i128::from(x) + i128::from(y) <= high,
                _ => false,
            };
            absolute || most.is_some_and(|m| m <= 0 && (self.ty(first).is_int() || self.state.exact(first))) || (wide && most.is_some_and(|m| self.relatively(first, m, true)))
        };
        let below = |first: Value, least: Option<i64>, other_least: Option<i64>| -> bool {
            let absolute = match (other_least, least) {
                (Some(x), Some(y)) => i128::from(x) + i128::from(y) >= low,
                _ => false,
            };
            absolute || least.is_some_and(|l| l >= 0 && (self.ty(first).is_int() || self.state.exact(first))) || (wide && least.is_some_and(|l| self.relatively(first, l, false)))
        };
        let upper = above(a, mb, self.most(a)) || (!subtracted && above(b, self.most(a), mb));
        let lower = below(a, lb, self.least(a)) || (!subtracted && below(b, self.least(a), lb));
        upper && lower
    }

    fn relatively(&self, value: Value, added: i64, upward: bool) -> bool {
        let start = node(value);
        let machine = |n: Node| match n {
            Node::Value(v) => self.ty(Value::from_u32(v)) == types::I64,
            Node::Length(_) | Node::Capacity(_) | Node::Zero => true,
            _ => false,
        };
        self.state.differences.reach(start, upward, crate::state::NEARBY).into_iter().any(|(w, d)| {
            w != start
                && machine(w)
                && match upward {
                    true => i128::from(d) + i128::from(added) <= 0,
                    false => i128::from(added) - i128::from(d) >= 0,
                }
        })
    }

    fn add(&mut self, out: Value, a: Value, b: Value, subtracted: bool) {
        if let Some(points) = self.pointer_sum(a, b, subtracted) {
            self.state.set_points(out, Some(points));
            return;
        }
        if self.state.points(a).is_some() || self.state.points(b).is_some() {
            return;
        }
        let operands = self.valid(a) && self.valid(b);
        if operands && self.exactly_add(a, b, subtracted, self.ty(out)) {
            self.register_sum(out, a, b, subtracted);
        }
    }

    fn terms(&mut self, value: Value, depth: u32, scale: i64, finest: i64, into: &mut Vec<(Value, i64)>, k: &mut i64) -> Option<()> {
        let value = self.resolve(value);
        if let Some(c) = self.state.constant(value) {
            *k = k.checked_add(c.checked_mul(scale)?)?;
            return Some(());
        }
        if self.state.points(value).is_some() {
            return None;
        }
        if depth == 0 {
            into.push((value, scale));
            return Some(());
        }
        let exact = self.settled(value);
        match defined_by(self.state.func, value) {
            Some(InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] }) if !exact => {
                self.terms(*a, depth - 1, scale, finest, into, k)?;
                self.terms(*b, depth - 1, scale, finest, into, k)
            }
            Some(InstructionData::Binary { opcode: Opcode::Isub, args: [a, b] }) if !exact && self.state.constant(*b).is_some() => {
                self.terms(*a, depth - 1, scale, finest, into, k)?;
                *k = k.checked_sub(self.state.constant(*b)?.checked_mul(scale)?)?;
                Some(())
            }
            Some(InstructionData::Binary { opcode: Opcode::Ishl, args: [x, s] }) if self.state.constant(*s).is_some_and(|s| (0..5).contains(&s) && element_sized(scale << s) && scale << s <= finest) => {
                self.terms(*x, depth - 1, scale.checked_mul(1i64 << self.state.constant(*s)?)?, finest, into, k)
            }
            Some(InstructionData::Binary { opcode: Opcode::Imul, args: [x, m] }) if self.state.constant(*m).is_some_and(|m| element_sized(scale * m) && scale * m <= finest) => {
                self.terms(*x, depth - 1, scale.checked_mul(self.state.constant(*m)?)?, finest, into, k)
            }
            Some(InstructionData::Binary { opcode: Opcode::Imul, args: [m, x] }) if self.state.constant(*m).is_some_and(|m| element_sized(scale * m) && scale * m <= finest) => {
                self.terms(*x, depth - 1, scale.checked_mul(self.state.constant(*m)?)?, finest, into, k)
            }
            _ => {
                into.push((value, scale));
                Some(())
            }
        }
    }

    pub fn register_sum(&mut self, out: Value, a: Value, b: Value, subtracted: bool) {
        let (a, b) = (node(self.resolve(a)), node(self.resolve(b)));
        if !subtracted {
            self.settle_partners(a, b, Some(out));
        }
        self.state.exact_sum(node(out), a, b, subtracted);
        self.state.sums.push((out, a, b, subtracted));
        self.state.set_exact(out);
        self.bound_by_form(out);
        if !subtracted {
            self.relate(node(out));
        }
    }

    fn form_of(&self, at: Node, times: i64, depth: u32, leaves: &mut Vec<(Node, i64)>, k: &mut i128) {
        if let Node::Value(v) = at
            && let Some(c) = self.state.constant(Value::from_u32(v))
        {
            *k += i128::from(c) * i128::from(times);
            return;
        }
        let parts = match at {
            Node::Value(v) if depth > 0 => self.state.sums.iter().rev().find(|&&(out, ..)| out.as_u32() == v).map(|&(_, x, y, subtracted)| (x, y, subtracted)),
            _ => None,
        };
        match parts {
            Some((x, y, subtracted)) => {
                self.form_of(x, times, depth - 1, leaves, k);
                self.form_of(y, if subtracted { -times } else { times }, depth - 1, leaves, k);
            }
            None => match leaves.iter_mut().find(|(leaf, _)| *leaf == at) {
                Some((_, coefficient)) => *coefficient += times,
                None => leaves.push((at, times)),
            },
        }
    }

    fn bound_by_form(&mut self, out: Value) {
        let (mut leaves, mut k) = (Vec::new(), 0i128);
        self.form_of(node(out), 1, 6, &mut leaves, &mut k);
        leaves.retain(|&(_, coefficient)| coefficient != 0);
        if leaves.len() > 4 {
            return;
        }
        let (mut low, mut high) = (k, k);
        for &(leaf, coefficient) in &leaves {
            let (Some(least), Some(most)) = (self.state.least(leaf), self.state.most(leaf)) else { return };
            let (a, b) = (i128::from(least) * i128::from(coefficient), i128::from(most) * i128::from(coefficient));
            low += a.min(b);
            high += a.max(b);
        }
        if let (Ok(low), Ok(high)) = (i64::try_from(low), i64::try_from(high)) {
            if let Some(low) = low.checked_neg() {
                self.state.bound(Node::Zero, node(out), low);
            }
            self.state.bound(node(out), Node::Zero, high);
        }
    }

    fn settle_partners(&mut self, a: Node, b: Node, except: Option<Value>) {
        let func = self.state.func;
        let partners: Vec<Value> = self
            .state
            .adds
            .iter()
            .copied()
            .filter(|&v| Some(v) != except)
            .filter(|&v| match defined_by(func, v) {
                Some(InstructionData::Binary { opcode: Opcode::Iadd | Opcode::SaddOverflow, args: [x, y] }) => {
                    let (x, y) = (node(self.resolve(*x)), node(self.resolve(*y)));
                    [x, y].iter().any(|&n| n == a || n == b)
                }
                _ => false,
            })
            .collect();
        for partner in partners {
            self.settle(partner, 4);
            if let Some(InstructionData::Binary { args, .. }) = defined_by(func, partner).cloned() {
                for operand in args {
                    self.settle(operand, 4);
                }
            }
        }
        for at in [a, b] {
            if let Node::Value(v) = at {
                self.settle(Value::from_u32(v), 4);
            }
        }
    }

    fn leaves(&mut self, at: Node, sign: i64, into: &mut Vec<(Node, i64)>, depth: u32) {
        match at {
            Node::Sum(id) if depth > 0 => {
                let (x, y) = self.state.sum_parts(id);
                self.leaves(x, sign, into, depth - 1);
                self.leaves(y, sign, into, depth - 1);
            }
            Node::Value(v) if depth > 0 => {
                let value = Value::from_u32(v);
                if let Some(InstructionData::Binary { opcode: Opcode::Isub, args: [p, q] }) = defined_by(self.state.func, value).cloned()
                    && self.settled(value)
                    && self.state.sums.iter().any(|&(out, _, _, subtracted)| out == value && subtracted)
                {
                    self.leaves(node(self.resolve(p)), sign, into, depth - 1);
                    self.leaves(node(self.resolve(q)), -sign, into, depth - 1);
                    return;
                }
                into.push((at, sign));
            }
            _ => into.push((at, sign)),
        }
    }

    pub fn sum_of(&mut self, a: Node, b: Node) -> Node {
        let mut leaves = Vec::new();
        self.leaves(a, 1, &mut leaves, 4);
        self.leaves(b, 1, &mut leaves, 4);
        let subtracted = leaves.iter().any(|&(_, sign)| sign < 0);
        let mut counted: Vec<(Node, i64)> = Vec::new();
        for (leaf, sign) in leaves {
            match counted.iter_mut().find(|(n, _)| *n == leaf) {
                Some((_, total)) => *total += sign,
                None => counted.push((leaf, sign)),
            }
        }
        counted.retain(|&(_, total)| total != 0);
        let cancelled = counted.iter().all(|&(_, total)| total == 1) && !counted.is_empty();
        if cancelled && subtracted {
            let mut nodes = counted.into_iter().map(|(n, _)| n);
            let first = nodes.next().expect("a leaf survives");
            return nodes.fold(first, |sum, leaf| self.plain_sum(sum, leaf));
        }
        self.plain_sum(a, b)
    }

    fn plain_sum(&mut self, a: Node, b: Node) -> Node {
        let fresh = !self.state.has_sum(a, b);
        if fresh {
            self.settle_partners(a, b, None);
        }
        let sum = self.state.sum_node(a, b);
        if fresh {
            self.relate(sum);
        }
        sum
    }

    fn sum_leaves(&self, at: Node, into: &mut Vec<Node>, depth: u32, k: &mut i64) {
        if let Node::Value(v) = at
            && let Some(c) = crate::condition::constant(self.state.func, Value::from_u32(v))
        {
            *k = k.saturating_add(c);
            return;
        }
        let parts = match at {
            Node::Sum(id) => Some(self.state.sum_parts(id)),
            Node::Value(v) => self.state.sums.iter().rev().find(|&&(out, _, _, subtracted)| out.as_u32() == v && !subtracted).map(|&(_, x, y, _)| (x, y)),
            _ => None,
        };
        match parts {
            Some((x, y)) if depth > 0 => {
                self.sum_leaves(x, into, depth - 1, k);
                self.sum_leaves(y, into, depth - 1, k);
            }
            _ => into.push(at),
        }
    }

    fn matched(&self, ours: &[Node], theirs: &[Node], known: &mut FxHashMap<(Node, Node), Option<i64>>) -> Option<i64> {
        if ours.len() > 6 {
            return None;
        }
        let costs: Vec<Vec<Option<i128>>> = ours
            .iter()
            .map(|&x| {
                theirs
                    .iter()
                    .map(|&y| *known.entry((x, y)).or_insert_with(|| self.state.differences.tightest_within(x, y, crate::state::NEARBY)))
                    .map(|cost| cost.map(i128::from))
                    .collect()
            })
            .collect();
        fn best(costs: &[Vec<Option<i128>>], row: usize, used: &mut Vec<bool>) -> Option<i128> {
            if row == costs.len() {
                return Some(0);
            }
            let mut found: Option<i128> = None;
            for column in 0..costs[row].len() {
                if used[column] {
                    continue;
                }
                let Some(cost) = costs[row][column] else { continue };
                used[column] = true;
                if let Some(rest) = best(costs, row + 1, used) {
                    found = Some(found.map_or(cost + rest, |known| known.min(cost + rest)));
                }
                used[column] = false;
            }
            found
        }
        best(&costs, 0, &mut vec![false; theirs.len()]).and_then(|total| i64::try_from(total).ok())
    }

    fn relate(&mut self, out: Node) {
        let (mut ours, mut ours_k) = (Vec::new(), 0i64);
        self.sum_leaves(out, &mut ours, 4, &mut ours_k);
        if ours.len() < 2 {
            return;
        }
        let mut partners: Vec<Node> = self
            .state
            .sums
            .iter()
            .filter(|&&(_, _, _, subtracted)| !subtracted)
            .map(|&(value, ..)| node(value))
            .chain((0..self.state.virtual_count()).map(|id| Node::Sum(id as u32)))
            .filter(|&partner| partner != out)
            .collect();
        let compared = &self.state.compared;
        partners.sort_by_key(|partner| compared.contains(partner));
        let mut tried = 0;
        let mut known = FxHashMap::default();
        for partner in partners.into_iter().rev() {
            let (mut theirs, mut theirs_k) = (Vec::new(), 0i64);
            self.sum_leaves(partner, &mut theirs, 4, &mut theirs_k);
            if theirs.len() != ours.len() || !theirs.iter().any(|leaf| ours.contains(leaf)) {
                continue;
            }
            tried += 1;
            if tried > crate::state::PARTNERS {
                break;
            }
            for &leaf in ours.iter().chain(&theirs) {
                if let Node::Value(v) = leaf {
                    self.settle(Value::from_u32(v), 4);
                }
            }
            let offset = ours_k.saturating_sub(theirs_k);
            if let Some(c) = self.matched(&ours, &theirs, &mut known).and_then(|c| c.checked_add(offset)) {
                self.state.bound(out, partner, c);
            }
            if let Some(c) = self.matched(&theirs, &ours, &mut known).and_then(|c| c.checked_sub(offset)) {
                self.state.bound(partner, out, c);
            }
        }
    }

    pub fn linear(&mut self, value: Value) -> Option<Place> {
        self.linear_at(value, i64::MAX)
    }

    fn linear_at(&mut self, value: Value, finest: i64) -> Option<Place> {
        let mut leaves = Vec::new();
        let mut k = 0i64;
        self.terms(value, 8, 1, finest, &mut leaves, &mut k)?;
        let Some(&(_, scale)) = leaves.first() else {
            return Some(Place::at(k));
        };
        if leaves.iter().any(|&(_, s)| s != scale) {
            return None;
        }
        let mut index = node(leaves[0].0);
        for &(leaf, _) in &leaves[1..] {
            index = self.sum_of(index, node(leaf));
        }
        Some(Place { index: Some(index), scale, k })
    }

    fn combined(&mut self, place: Place, by: Place, subtracted: bool) -> Option<Place> {
        if subtracted {
            return match by.index {
                None => place.moved(by.k.checked_neg()?),
                Some(_) => None,
            };
        }
        match (place.index, by.index) {
            (_, None) => place.moved(by.k),
            (None, Some(_)) => Some(Place { index: by.index, scale: by.scale, k: place.k.checked_add(by.k)? }),
            (Some(x), Some(y)) if place.scale == by.scale => {
                let sum = self.sum_of(x, y);
                Some(Place { index: Some(sum), scale: place.scale, k: place.k.checked_add(by.k)? })
            }
            _ => None,
        }
    }

    fn pointer_sum(&mut self, a: Value, b: Value, subtracted: bool) -> Option<Points> {
        let (pointer, offset) = match (self.state.points(a).cloned(), self.state.points(b).cloned()) {
            (Some(p), None) => (p, b),
            (None, Some(p)) if !subtracted => (p, a),
            _ => return None,
        };
        let finest = match &pointer {
            Points::Array { instance, .. } => i64::from(self.state.layout(*instance).stride),
            _ => i64::MAX,
        };
        let by = self.linear_at(offset, finest)?;
        match pointer {
            Points::Array { instance, low, high, nullable } => {
                let whole = Place { index: Some(node(self.resolve(offset))), scale: 1, k: 0 };
                let joined = |place: Place, checker: &mut Self| match checker.combined(place, by, subtracted) {
                    Some(done) => Some(done),
                    None if place.scale == 1 && checker.settled(offset) => checker.combined(place, whole, subtracted),
                    None if place.index.is_some() && by.scale > place.scale => {
                        let finer = checker.linear_at(offset, place.scale)?;
                        checker.combined(place, finer, subtracted)
                    }
                    None => None,
                };
                let low = joined(low, self)?;
                let high = joined(high, self)?;
                Some(Points::Array { instance, low, high, nullable })
            }
            Points::Mem { ty, low, high, nullable } if by.index.is_none() => {
                let k = if subtracted { by.k.checked_neg()? } else { by.k };
                Some(Points::Mem { ty, low: low.checked_add(k)?, high: high.checked_add(k)?, nullable })
            }
            Points::Slot { slot, low, high } if by.index.is_none() => {
                let k = if subtracted { by.k.checked_neg()? } else { by.k };
                Some(Points::Slot { slot, low: low.checked_add(k)?, high: high.checked_add(k)? })
            }
            _ => None,
        }
    }

    fn repeated(&mut self, opcode: Opcode, out: Value, a: Value, b: Value) {
        let commutes = matches!(opcode, Opcode::Fadd | Opcode::Fmul | Opcode::Fmin | Opcode::Fmax | Opcode::Iadd | Opcode::Imul | Opcode::Band | Opcode::Smin | Opcode::Smax);
        let twin = |v: Value| self.state.twins.iter().rev().find(|&&(out, _)| out == v).map_or(v, |&(_, first)| first);
        let (a, b) = (twin(a), twin(b));
        let (ca, cb) = (self.state.constant(a), self.state.constant(b));
        let same = |x: Value, y: Value, cy: Option<i64>| x == y || cy.is_some_and(|cy| self.state.constant(x) == Some(cy) && self.ty(x) == self.ty(y));
        let earlier = self
            .state
            .repeated
            .iter()
            .find(|&&(op, x, y, _)| op == opcode && ((same(x, a, ca) && same(y, b, cb)) || (commutes && same(x, b, cb) && same(y, a, ca))))
            .map(|&(.., earlier)| earlier);
        match earlier {
            Some(earlier) if self.ty(out).is_int() => {
                self.state.twins.push((out, earlier));
                if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                    eprintln!("DEBUG repeated {out} = {earlier}");
                }
                self.state.equate(node(out), node(earlier), 0);
                if self.state.exact(earlier) {
                    self.state.set_exact(out);
                }
            }
            Some(earlier) => {
                self.state.equate(float(out), float(earlier), 0);
                if self.state.whole(earlier) {
                    self.state.set_whole(out);
                }
                if self.state.exact(earlier) {
                    self.state.equate(node(out), node(earlier), 0);
                    self.state.set_exact(out);
                }
            }
            None => self.state.repeated.push((opcode, a, b, out)),
        }
    }

    fn multiply(&mut self, out: Value, a: Value, b: Value) {
        if !self.valid(a) || !self.valid(b) {
            return;
        }
        if [a, b].iter().any(|&f| matches!(self.state.constant(f), Some(0 | 1))) {
            self.exact_product(out, a, b);
            return;
        }
        let corners = [(self.least(a), self.least(b)), (self.least(a), self.most(b)), (self.most(a), self.least(b)), (self.most(a), self.most(b))];
        let products: Option<Vec<i128>> = corners.iter().map(|&(x, y)| Some(i128::from(x?) * i128::from(y?))).collect();
        let (low, high) = type_range(self.ty(out));
        if let Some(products) = products
            && products.iter().all(|&p| p >= low && p <= high)
        {
            self.exact_product(out, a, b);
            return;
        }
        if self.state.certified.contains(&out) || self.within_certified(a, b).is_some() {
            self.exact_product(out, a, b);
        }
    }

    fn within_certified(&mut self, a: Value, b: Value) -> Option<Value> {
        let (a, b) = (self.resolve(a), self.resolve(b));
        let products = self.state.products.clone();
        for (certified, x, y) in products {
            for (factor, mine, theirs) in [(y, a, x), (x, a, y), (y, b, x), (x, b, y)] {
                let other = if mine == a { b } else { a };
                if other != factor {
                    continue;
                }
                let nonnegative = self.holds(Node::Zero, node(factor), 0);
                let within = self.holds(Node::Zero, node(mine), 0) && self.holds(node(mine), node(theirs), 0) && self.holds(Node::Zero, node(theirs), 0);
                if nonnegative && within {
                    return Some(certified);
                }
            }
        }
        None
    }

    pub fn exact_product(&mut self, out: Value, a: Value, b: Value) {
        let (a, b) = (self.resolve(a), self.resolve(b));
        self.product_bounds(out, a, b);
        for (factor, other) in [(a, b), (b, a)] {
            if self.state.constant(factor) == Some(1) {
                self.state.equate(node(out), node(other), 0);
            }
        }
        let existing = self.state.products.clone();
        for (certified, x, y) in existing {
            for (shared, mine, theirs) in [(x, a, y), (x, b, y), (y, a, x), (y, b, x)] {
                let other = if mine == a { b } else { a };
                if other != shared || !self.holds(Node::Zero, node(shared), 0) {
                    continue;
                }
                if self.holds(Node::Zero, node(mine), 0) && self.holds(node(mine), node(theirs), 0) {
                    self.state.bound(node(out), node(certified), 0);
                    self.state.bound(Node::Zero, node(out), 0);
                }
            }
        }
        self.state.products.push((out, a, b));
        self.state.set_exact(out);
    }

    fn shift_left(&mut self, out: Value, a: Value, b: Value) {
        if let Some(s) = self.state.constant(b).filter(|s| (0..63).contains(s)) {
            if !self.valid(a) {
                return;
            }
            let (Some(least), Some(most)) = (self.least(a), self.most(a)) else { return };
            let (least, most) = (i128::from(least) << s, i128::from(most) << s);
            let (low, high) = type_range(self.ty(out));
            if least >= low && most <= high {
                self.state.bound(Node::Zero, node(out), (-least) as i64);
                self.state.bound(node(out), Node::Zero, most as i64);
                self.state.set_exact(out);
            }
            return;
        }
        if let (Some(c), Some(0), Some(k)) = (self.state.constant(a), self.least(b), self.most(b))
            && c >= 0
            && self.valid(b)
            && k < 63
            && (i128::from(c) << k) <= type_range(self.ty(out)).1
        {
            self.state.bound(Node::Zero, node(out), -c);
            self.state.bound(node(out), Node::Zero, (i128::from(c) << k) as i64);
            self.state.set_exact(out);
        }
    }

    fn shift_right(&mut self, out: Value, a: Value, b: Value, signed: bool) {
        let Some(s) = self.state.constant(b).filter(|s| (1..64).contains(s)) else { return };
        let bits = i64::from(self.ty(out).bits());
        if s >= bits || bits > 64 {
            return;
        }
        match signed {
            false => {
                self.state.bound(Node::Zero, node(out), 0);
                if bits - s < 63 {
                    self.state.bound(node(out), Node::Zero, (1i64 << (bits - s)) - 1);
                }
            }
            true => {
                self.state.bound(Node::Zero, node(out), 1i64 << (bits - 1 - s));
                self.state.bound(node(out), Node::Zero, (1i64 << (bits - 1 - s)) - 1);
            }
        }
        if self.valid(a) && self.least(a).is_some_and(|l| l >= 0) {
            self.state.bound(node(out), node(a), 0);
            self.state.bound(Node::Zero, node(out), 0);
        }
        if self.valid(a)
            && let (Some(least), Some(most)) = (self.least(a), self.most(a))
            && (signed || least >= 0)
        {
            self.state.bound(Node::Zero, node(out), -(least >> s));
            self.state.bound(node(out), Node::Zero, most >> s);
        }
        self.state.set_exact(out);
    }

    fn mask(&mut self, out: Value, a: Value, b: Value) {
        let (masked, m) = match (self.state.constant(b), self.state.constant(a)) {
            (Some(m), _) => (self.resolve(a), m),
            (None, Some(m)) => (self.resolve(b), m),
            _ => return,
        };
        if m < 0 || !self.ty(out).is_int() {
            return;
        }
        if let Some(&(same, ..)) = self.state.masks.iter().find(|&&(_, x, c)| x == masked && c == m) {
            self.state.equate(node(out), node(same), 0);
        }
        self.state.masks.push((out, masked, m));
        self.state.bound(Node::Zero, node(out), 0);
        self.state.bound(node(out), Node::Zero, m);
        if self.valid(masked) && self.least(masked).is_some_and(|l| l >= 0) {
            self.state.bound(node(out), node(masked), 0);
        }
        self.state.set_exact(out);
    }

    fn divide(&mut self, inst: Inst, opcode: Opcode, out: Value, a: Value, b: Value) -> Result<(), Refusal> {
        let nonzero = self.unequal(b, 0) || (self.valid(b) && (self.least(b).is_some_and(|l| l > 0) || self.most(b).is_some_and(|m| m < 0)));
        if !nonzero {
            return Err(self.refuse(Rule::R36, inst, "the divisor is not shown not zero"));
        }
        if opcode == Opcode::Sdiv {
            let not_least = self.valid(a) && self.least(a).is_some_and(|l| l > i64::MIN);
            let not_minus_one = self.least(b).is_some_and(|l| l >= 0) || self.most(b).is_some_and(|m| m < -1) || self.unequal(b, -1);
            if !not_least && !not_minus_one {
                return Err(self.refuse(Rule::R36, inst, "the dividend may be the least integer while the divisor may be minus one"));
            }
        }
        let Some(d) = self.state.constant(b) else { return Ok(()) };
        match opcode {
            Opcode::Urem if d >= 2 => {
                self.state.bound(Node::Zero, node(out), 0);
                self.state.bound(node(out), Node::Zero, d - 1);
                self.state.set_exact(out);
            }
            Opcode::Srem if d >= 2 => {
                let nonnegative = self.valid(a) && self.least(a).is_some_and(|l| l >= 0);
                self.state.bound(Node::Zero, node(out), if nonnegative { 0 } else { d - 1 });
                self.state.bound(node(out), Node::Zero, d - 1);
                if nonnegative {
                    self.state.bound(node(out), node(a), 0);
                }
                self.state.set_exact(out);
            }
            Opcode::Udiv | Opcode::Sdiv if d >= 1 && self.valid(a) && self.least(a).is_some_and(|l| l >= 0) => {
                self.state.bound(Node::Zero, node(out), 0);
                self.state.bound(node(out), node(a), 0);
                if let Some(most) = self.most(a) {
                    self.state.bound(node(out), Node::Zero, most / d);
                }
                self.state.set_exact(out);
            }
            _ => {}
        }
        Ok(())
    }

    fn arm_unequal(&mut self, arm: Value, c: i64) -> bool {
        match self.state.constant(arm) {
            Some(k) => k != c,
            None => self.unequal(arm, c) || (self.valid(arm) && (self.least(arm).is_some_and(|l| l > c) || self.most(arm).is_some_and(|m| m < c))),
        }
    }

    pub fn unequal(&self, value: Value, c: i64) -> bool {
        let value = node(self.resolve(value));
        self.state.unequal.contains(&(value, c))
    }

    fn choose(&mut self, out: Value, a: Value, b: Value, lesser: bool) {
        if !self.valid(a) || !self.valid(b) {
            return;
        }
        for operand in [a, b] {
            match lesser {
                true => self.state.bound(node(out), node(operand), 0),
                false => self.state.bound(node(operand), node(out), 0),
            }
        }
        let floors = [self.least(a), self.least(b)];
        let ceilings = [self.most(a), self.most(b)];
        let joined = |values: [Option<i64>; 2], pick: fn(i64, i64) -> i64| values[0].zip(values[1]).map(|(x, y)| pick(x, y));
        let (least, most) = match lesser {
            true => (joined(floors, i64::min), joined(ceilings, i64::min)),
            false => (joined(floors, i64::max), joined(ceilings, i64::max)),
        };
        if let Some(least) = least.and_then(i64::checked_neg) {
            self.state.bound(Node::Zero, node(out), least);
        }
        if let Some(most) = most {
            self.state.bound(node(out), Node::Zero, most);
        }
        self.state.set_exact(out);
    }

    fn arm_range(&mut self, value: Value, depth: u32) -> (Option<i64>, Option<i64>) {
        let value = self.resolve(value);
        let func = self.state.func;
        if depth > 0
            && self.ty(value).is_int()
            && let Some(InstructionData::Ternary { opcode: Opcode::Select, args: [c, a, b] }) = defined_by(func, value).copied()
        {
            let mut joined: Option<(Option<i64>, Option<i64>)> = None;
            for (arm, taken) in [(a, true), (b, false)] {
                let mark = self.state.mark();
                let mut atoms = Vec::new();
                match taken {
                    true => crate::condition::when_true(func, c, &mut atoms),
                    false => crate::condition::when_false(func, c, &mut atoms),
                }
                self.apply_all(&atoms);
                let range = match self.state.consistent() {
                    true => Some(self.arm_range(arm, depth - 1)),
                    false => None,
                };
                self.state.restore(mark);
                if let Some((low, high)) = range {
                    joined = Some(match joined {
                        None => (low, high),
                        Some((l, h)) => (l.zip(low).map(|(x, y)| x.min(y)), h.zip(high).map(|(x, y)| x.max(y))),
                    });
                }
            }
            return joined.unwrap_or((None, None));
        }
        match self.valid(value) {
            true => (self.least(value), self.most(value)),
            false => (None, None),
        }
    }

    fn select(&mut self, out: Value, c: Value, a: Value, b: Value) {
        let func = self.state.func;
        let c = self.resolve(c);
        let (a, b) = (self.resolve(a), self.resolve(b));
        if self.ty(out).is_int() && self.state.points(a).is_none() && self.state.points(b).is_none() {
            let (low, high) = self.arm_range(out, 3);
            if let Some(low) = low.and_then(i64::checked_neg) {
                self.state.bound(Node::Zero, node(out), low);
            }
            if let Some(high) = high {
                self.state.bound(node(out), Node::Zero, high);
            }
        }
        if let (Some(mut pa), Some(mut pb)) = (self.state.points(a).cloned(), self.state.points(b).cloned()) {
            if let Some(InstructionData::IntCompare { cond, args: [x, y], .. }) = defined_by(func, c) {
                let (x, y) = (self.resolve(*x), self.resolve(*y));
                let tested = match (self.state.constant(x), self.state.constant(y)) {
                    (_, Some(0)) => Some(x),
                    (Some(0), _) => Some(y),
                    _ => None,
                };
                match (*cond, tested) {
                    (IntCC::Equal, Some(t)) if t == b => pb = pb.not_null(),
                    (IntCC::NotEqual, Some(t)) if t == a => pa = pa.not_null(),
                    _ => {}
                }
            }
            let joined = joined_points(&pa, &pb).or_else(|| self.widened_points(out, &pa, &pb));
            if let Some(joined) = joined {
                self.state.set_points(out, Some(joined));
            }
            return;
        }
        if self.ty(out).is_float() && self.state.whole(a) && self.state.whole(b) {
            self.state.set_whole(out);
        }
        if let Some(InstructionData::IntCompare { cond, args: [x, y], .. }) = defined_by(func, c) {
            let (x, y) = (self.resolve(*x), self.resolve(*y));
            let lesser = match (*cond, (x, y) == (a, b), (x, y) == (b, a)) {
                (IntCC::SignedLessThan | IntCC::SignedLessThanOrEqual, true, _) | (IntCC::SignedGreaterThan | IntCC::SignedGreaterThanOrEqual, _, true) => Some(true),
                (IntCC::SignedGreaterThan | IntCC::SignedGreaterThanOrEqual, true, _) | (IntCC::SignedLessThan | IntCC::SignedLessThanOrEqual, _, true) => Some(false),
                _ => None,
            };
            if let Some(lesser) = lesser {
                self.choose(out, a, b, lesser);
                return;
            }
            if *cond == IntCC::Equal && y == b || *cond == IntCC::Equal && x == b {
                let tested = if x == b { y } else { x };
                if let (Some(k), Some(t)) = (self.state.constant(a), self.state.constant(tested))
                    && k != t
                {
                    self.state.unequal.push((node(out), t));
                }
            }
        }
        let mut excluded: Vec<i64> = self.state.unequal.iter().filter(|&&(n, _)| n == node(a) || n == node(b)).map(|&(_, c)| c).collect();
        excluded.extend([a, b].iter().filter_map(|&arm| self.state.constant(arm)));
        excluded.push(0);
        excluded.sort_unstable();
        excluded.dedup();
        for c in excluded {
            if self.arm_unequal(a, c) && self.arm_unequal(b, c) && !self.unequal(out, c) {
                self.state.unequal.push((node(out), c));
            }
        }
        if !self.valid(a) || !self.valid(b) {
            return;
        }
        let floors = self.least(a).zip(self.least(b)).map(|(x, y)| x.min(y));
        let ceilings = self.most(a).zip(self.most(b)).map(|(x, y)| x.max(y));
        if let Some(floor) = floors.and_then(i64::checked_neg) {
            self.state.bound(Node::Zero, node(out), floor);
        }
        if let Some(ceiling) = ceilings {
            self.state.bound(node(out), Node::Zero, ceiling);
        }
        for (one, other) in [(a, b), (b, a)] {
            if let Some(apart) = self.state.tightest(node(other), node(one)) {
                self.state.bound(node(out), node(one), apart.max(0));
            }
            if let Some(apart) = self.state.tightest(node(one), node(other)) {
                self.state.bound(node(one), node(out), apart.max(0));
            }
        }
        self.state.set_exact(out);
    }

    fn widened_points(&mut self, out: Value, a: &Points, b: &Points) -> Option<Points> {
        let (Points::Array { instance: ia, low: la, high: ha, nullable: na }, Points::Array { instance: ib, low: lb, high: hb, nullable: nb }) = (a, b) else {
            return None;
        };
        if la != ha || lb != hb || la != lb || la.index.is_some() {
            return None;
        }
        let (x, y) = (self.state.layout(*ia).clone(), self.state.layout(*ib).clone());
        let alike = x.header == y.header && x.stride == y.stride && x.length_offset == y.length_offset && x.capacity_offset == y.capacity_offset && x.elements == y.elements;
        if !alike || [*ia, *ib].iter().any(|&i| self.state.instances[i as usize].frame.is_some()) {
            return None;
        }
        let layout = ArrayLayout { longest: x.longest.max(y.longest), shortest: x.shortest.min(y.shortest), ..x };
        let instance = self.state.start_instance(layout, out);
        Some(Points::Array { instance, low: *la, high: *ha, nullable: *na || *nb })
    }

    fn float_value(&self, value: Value) -> Option<f64> {
        if let Some(InstructionData::UnaryIeee64 { opcode: Opcode::F64const, imm }) = defined_by(self.state.func, value) {
            return Some(f64::from_bits(imm.bits()));
        }
        let at = float(self.resolve(value));
        self.state.float_constants().iter().copied().find(|&bits| self.state.holds_near(at, Node::FloatConst(bits), 0) && self.state.holds_near(Node::FloatConst(bits), at, 0)).map(f64::from_bits)
    }

    fn folded(&mut self, out: Value, opcode: Opcode, a: Value, b: Value) -> bool {
        let (Some(x), Some(y)) = (self.float_value(a), self.float_value(b)) else { return false };
        let value = match opcode {
            Opcode::Fadd => x + y,
            Opcode::Fsub => x - y,
            Opcode::Fmul => x * y,
            _ => x / y,
        };
        if value.is_nan() {
            return false;
        }
        let constant = self.state.float_constant(value.to_bits());
        self.state.equate(float(out), constant, 0);
        if value.fract() == 0.0 {
            self.state.set_whole(out);
            if value.abs() <= EXACT_FLOAT as f64 {
                self.state.equate(node(out), Node::Zero, value as i64);
                self.state.set_exact(out);
            }
        }
        true
    }

    fn rounded_floats(&mut self, out: Value, arg: Value, opcode: Opcode) {
        let source = float(arg);
        match opcode {
            Opcode::Ceil => self.state.bound(source, float(out), 0),
            Opcode::Floor => self.state.bound(float(out), source, 0),
            _ => return,
        }
        let upward = opcode == Opcode::Ceil;
        for (at, d) in self.state.differences.reach(source, !upward, crate::state::NEARBY) {
            let whole = match at {
                Node::FloatConst(bits) => f64::from_bits(bits).fract() == 0.0,
                Node::Float(w) => self.state.whole(Value::from_u32(w)),
                _ => false,
            };
            if d <= 0 && whole && at != source {
                match upward {
                    true => self.state.bound(float(out), at, 0),
                    false => self.state.bound(at, float(out), 0),
                }
            }
        }
    }

    fn rounded(&mut self, out: Value, arg: Value) {
        let source = float(arg);
        let limit = EXACT_FLOAT as f64;
        let (mut low, mut high) = (false, false);
        for (upward, reached) in [(false, self.state.differences.reach(source, false, crate::state::NEARBY)), (true, self.state.differences.reach(source, true, crate::state::NEARBY))] {
            for (at, d) in reached {
                if d > 0 {
                    continue;
                }
                match at {
                    Node::FloatConst(bits) => {
                        let c = f64::from_bits(bits);
                        if c.is_nan() || c.abs() > limit {
                            continue;
                        }
                        match upward {
                            false => {
                                self.state.bound(Node::Zero, node(out), -(c.floor() as i64));
                                low = true;
                            }
                            true => {
                                self.state.bound(node(out), Node::Zero, c.ceil() as i64);
                                high = true;
                            }
                        }
                    }
                    Node::Float(w) if self.state.exact(Value::from_u32(w)) => match upward {
                        false => self.state.bound(Node::Value(w), node(out), 0),
                        true => self.state.bound(node(out), Node::Value(w), 0),
                    },
                    _ => {}
                }
            }
        }
        if low && high {
            self.state.set_exact(out);
        }
    }

    fn float_sum(&mut self, out: Value, a: Value, b: Value, subtracted: bool) {
        let zero = self.state.float_constant(0);
        let nonnegative = |checker: &Self, v: Value| checker.state.holds(zero, float(v), 0);
        match subtracted {
            false => {
                if nonnegative(self, b) {
                    self.state.bound(float(a), float(out), 0);
                }
                if nonnegative(self, a) {
                    self.state.bound(float(b), float(out), 0);
                }
            }
            true => {
                if nonnegative(self, b) {
                    self.state.bound(float(out), float(a), 0);
                }
            }
        }
        if self.state.whole(a) && self.state.whole(b) {
            self.state.set_whole(out);
        }
    }

    fn converted_from(&mut self, out: Value, arg: Value) {
        self.state.set_whole(out);
        if !self.valid(arg) {
            return;
        }
        if self.exactly_floated(arg) {
            self.state.equate(node(out), node(arg), 0);
            self.state.set_exact(out);
        }
        if let Some(least) = self.least(arg) {
            let c = self.state.float_constant((least as f64).to_bits());
            self.state.bound(c, float(out), 0);
        }
        if let Some(most) = self.most(arg) {
            let c = self.state.float_constant((most as f64).to_bits());
            self.state.bound(float(out), c, 0);
        }
        self.state.conversions.push((out, self.resolve(arg)));
    }

    pub fn exactly_floated(&mut self, int: Value) -> bool {
        let int = node(self.resolve(int));
        self.state.most(int).is_some_and(|most| most <= EXACT_FLOAT) && self.state.least(int).is_some_and(|least| least >= -EXACT_FLOAT)
    }

    fn truncated_to(&mut self, out: Value, from: Value) {
        if self.settled(from) {
            self.state.equate(node(out), node(self.resolve(from)), 0);
        }
        let whole = self.state.whole(from);
        let source = float(self.resolve(from));
        let zero = self.state.float_constant(0);
        let nonnegative = self.state.holds_near(zero, source, 0);
        let below = self.state.differences.reach(source, false, crate::state::NEARBY);
        let above = self.state.differences.reach(source, true, crate::state::NEARBY);
        let clamp = |x: f64| -> i64 {
            if x >= i64::MAX as f64 {
                i64::MAX
            } else if x <= i64::MIN as f64 {
                i64::MIN
            } else {
                x as i64
            }
        };
        for &(reached, d) in &below {
            if d > 0 {
                continue;
            }
            let strict = d < 0;
            match reached {
                Node::FloatConst(bits) => {
                    let value = f64::from_bits(bits);
                    let integral = value.fract() == 0.0 && value.abs() < EXACT_FLOAT as f64;
                    let mut least = clamp(value.trunc());
                    if integral && (whole || value >= 0.0) && strict {
                        least += 1;
                    }
                    self.state.bound(Node::Zero, node(out), least.checked_neg().unwrap_or(i64::MAX));
                }
                Node::Float(other) => {
                    let other = Value::from_u32(other);
                    if let Some(&(_, int)) = self.state.conversions.iter().find(|&&(f, _)| f == other)
                        && self.exactly_floated(int)
                    {
                        self.state.bound(node(int), node(out), 0);
                    }
                    if let Some(&(truncated, _)) = self.state.truncations.iter().find(|&&(_, f)| f == other) {
                        self.state.bound(node(truncated), node(out), 0);
                    }
                }
                _ => {}
            }
        }
        for &(reached, d) in &above {
            if d > 0 {
                continue;
            }
            let strict = d < 0;
            match reached {
                Node::FloatConst(bits) => {
                    let value = f64::from_bits(bits);
                    let integral = value.fract() == 0.0 && value.abs() < EXACT_FLOAT as f64;
                    let mut most = clamp(value.trunc());
                    if integral && (whole || nonnegative) && strict {
                        most -= 1;
                    }
                    self.state.bound(node(out), Node::Zero, most);
                }
                Node::Float(other) => {
                    let other = Value::from_u32(other);
                    if let Some(&(_, int)) = self.state.conversions.iter().find(|&&(f, _)| f == other) {
                        if strict {
                            self.state.bound(node(out), node(int), if nonnegative || whole { -1 } else { 0 });
                        } else if self.exactly_floated(int) {
                            self.state.bound(node(out), node(int), 0);
                        }
                    }
                    if let Some(&(truncated, _)) = self.state.truncations.iter().find(|&&(_, f)| f == other) {
                        self.state.bound(node(out), node(truncated), 0);
                    }
                }
                _ => {}
            }
        }
        self.state.truncations.push((out, self.resolve(from)));
        self.state.set_exact(out);
    }

    pub fn meets(&mut self, value: Value, fact: &Fact) -> bool {
        let value = self.resolve(value);
        match fact {
            Fact::DynamicRange { min, max, .. } => match (min.base, max.base) {
                (None, None) => {
                    self.ty(value).is_int() && self.holds(Node::Zero, node(value), min.offset.checked_neg().unwrap_or(i64::MAX)) && self.holds(node(value), Node::Zero, max.offset)
                }
                _ => false,
            },
            Fact::Range { bit_width, min, max } => {
                let width_ok = *bit_width == self.ty(value).bits() as u16 || *bit_width == 64;
                width_ok
                    && self.ty(value).is_int()
                    && i64::try_from(*min).is_ok_and(|min| self.holds(Node::Zero, node(value), -min))
                    && i64::try_from(*max).is_ok_and(|max| self.holds(node(value), Node::Zero, max))
            }
            Fact::Mem { ty, min_offset, max_offset, nullable } => match self.state.points(value) {
                Some(Points::Mem { ty: held, low, high, nullable: may_be_null }) => {
                    held == ty && *low >= *min_offset as i64 && *high <= *max_offset as i64 && (*nullable || !*may_be_null)
                }
                _ => false,
            },
            Fact::ArrayPointer { layout, offset, nullable, counted: None, .. } => match self.state.points(value).cloned() {
                Some(Points::Array { instance, low, high, nullable: may_be_null }) => {
                    let exact = low == high && low.index.is_none() && low.k == *offset;
                    exact && (*nullable || !may_be_null) && self.fits(instance, layout)
                }
                _ => false,
            },
            _ => false,
        }
    }

    pub fn fits(&mut self, instance: u32, owed: &ArrayLayout) -> bool {
        let held = self.state.layout(instance).clone();
        let instance = self.state.current(instance);
        let alike = held.header == owed.header
            && held.stride == owed.stride
            && held.length_offset == owed.length_offset
            && held.capacity_offset == owed.capacity_offset
            && held.elements == owed.elements;
        let length = Node::Length(instance);
        let long_enough = held.shortest >= owed.shortest || self.holds(Node::Zero, length, -(owed.shortest.min(i64::MAX as u64) as i64));
        let short_enough = held.longest <= owed.longest || self.holds(length, Node::Zero, owed.longest.min(i64::MAX as u64) as i64);
        let capacity_enough = held.capacity_offset.is_none()
            || held.longest <= owed.longest
            || self.holds(Node::Capacity(instance), Node::Zero, owed.longest.min(i64::MAX as u64) as i64);
        alike && long_enough && short_enough && capacity_enough
    }

    fn address(&self, address: Value, offset: Offset32) -> Option<Points> {
        let k = i64::from(offset);
        match self.state.points(address)?.clone() {
            Points::Array { instance, low, high, nullable } => Some(Points::Array { instance, low: low.moved(k)?, high: high.moved(k)?, nullable }),
            Points::Mem { ty, low, high, nullable } => Some(Points::Mem { ty, low: low.checked_add(k)?, high: high.checked_add(k)?, nullable }),
            Points::Slot { slot, low, high } => Some(Points::Slot { slot, low: low.checked_add(k)?, high: high.checked_add(k)? }),
        }
    }

    fn flags_promised(&mut self, inst: Inst, flags: MemFlags, points: &Points, size: i64) -> Result<(), Refusal> {
        let data = self.state.func.dfg.mem_flags[flags];
        if data.alias_region().is_some() {
            return Err(self.refuse(Rule::R18, inst, "an alias region"));
        }
        if data.aligned() && !self.aligned(points, size) {
            return Err(self.refuse(Rule::R18, inst, "the access is marked aligned and its address may not be a multiple of its size"));
        }
        if data.readonly() || data.can_move() {
            let readonly_field = match points {
                Points::Mem { ty, low, high, .. } if low == high => {
                    matches!(self.field(*ty, *low, size), Some((_, true, _)))
                }
                Points::Array { instance, low, .. } => self.state.lent(*instance) && past_refs(low, self.state.layout(*instance)),
                _ => false,
            };
            if !readonly_field {
                return Err(self.refuse(Rule::R18, inst, "readonly or can_move on memory that is not a read-only field"));
            }
        }
        Ok(())
    }

    fn factor_of(&self, at: Node, depth: u32) -> i64 {
        if depth == 0 {
            return 1;
        }
        match at {
            Node::Sum(id) => {
                let (a, b) = self.state.sum_parts(id);
                gcd(self.factor_of(a, depth - 1), self.factor_of(b, depth - 1))
            }
            Node::Value(v) => match defined_by(self.state.func, Value::from_u32(v)) {
                Some(InstructionData::Binary { opcode: Opcode::Ishl, args: [x, s] }) => match self.state.constant(*s) {
                    Some(s) if (0..16).contains(&s) => (1i64 << s).saturating_mul(self.factor_of(node(self.resolve(*x)), depth - 1)),
                    _ => 1,
                },
                Some(InstructionData::Binary { opcode: Opcode::Imul, args: [x, m] }) => match (self.state.constant(*m), self.state.constant(*x)) {
                    (Some(m), _) if m != 0 => m.abs().saturating_mul(self.factor_of(node(self.resolve(*x)), depth - 1)),
                    (_, Some(c)) if c != 0 => c.abs().saturating_mul(self.factor_of(node(self.resolve(*m)), depth - 1)),
                    _ => 1,
                },
                Some(InstructionData::Binary { opcode: Opcode::Iadd, args: [x, y] }) => {
                    gcd(self.factor_of(node(self.resolve(*x)), depth - 1), self.factor_of(node(self.resolve(*y)), depth - 1))
                }
                _ => 1,
            },
            _ => 1,
        }
    }

    fn aligned(&self, points: &Points, size: i64) -> bool {
        let multiple = |place: &Place| {
            place.k % size == 0 && place.index.is_none_or(|index| place.scale.saturating_mul(self.factor_of(index, 4)) % size == 0)
        };
        match points {
            Points::Array { low, high, .. } => size <= 16 && multiple(low) && multiple(high),
            Points::Mem { low, high, .. } => size <= 8 && low % size == 0 && high % size == 0,
            Points::Slot { slot, low, high } => {
                let align = 1i64 << self.state.func.sized_stack_slots[*slot].align_shift.min(4);
                size <= align && low % size == 0 && high % size == 0
            }
        }
    }

    fn element_of_nullable(&self, points: &Points) -> bool {
        match points {
            Points::Array { instance, low, .. } => {
                let header = self.state.layout(*instance).header as i64;
                low.index.is_some() || low.k >= header
            }
            _ => false,
        }
    }

    fn slot_type(&self, slot: StackSlot) -> Option<MemoryType> {
        match &self.state.func.sized_stack_slots[slot].fact {
            Some(Fact::Mem { ty, .. }) => Some(*ty),
            _ => None,
        }
    }

    fn field(&self, ty: MemoryType, offset: i64, size: i64) -> Option<(Type, bool, Option<Fact>)> {
        match &self.state.func.memory_types[ty] {
            MemoryTypeData::Struct { fields, .. } => fields
                .iter()
                .find(|field| field.offset as i64 == offset && i64::from(field.ty.bytes()) == size)
                .map(|field| (field.ty, field.readonly, field.fact.clone())),
            _ => None,
        }
    }

    fn element_access(&mut self, inst: Inst, instance: u32, low: Place, high: Place, size: i64, write: bool) -> Result<(), Refusal> {
        let layout = self.state.layout(instance).clone();
        let instance = self.state.current(instance);
        let (header, stride) = (layout.header as i64, i64::from(layout.stride));
        let limit = if write && layout.capacity_offset.is_some() { Node::Capacity(instance) } else { Node::Length(instance) };
        if !self.at_least(low, header) {
            if std::env::var("COUNT_IR_DEBUG").is_ok() {
                self.explain(inst, low);
            }
            return Err(self.refuse(Rule::R12, inst, "the offset may fall before the elements"));
        }
        if !self.within(high, size, header, stride, limit) {
            if std::env::var("COUNT_IR_DEBUG").is_ok() {
                self.explain(inst, high);
            }
            let bound = if write { "capacity" } else { "length" };
            return Err(self.refuse(Rule::R12, inst, format!("the access may reach past the {bound}")));
        }
        Ok(())
    }

    fn explain(&mut self, inst: Inst, place: Place) {
        eprintln!("DEBUG refused {} at {place:?}", self.state.func.dfg.display_inst(inst));
        if let Ok(probe) = std::env::var("COUNT_IR_PROBE") {
            let nodes: Vec<Node> = probe.split(',').map(|v| match v {
                "0" => Node::Zero,
                v if v.starts_with('L') => Node::Length(self.state.current(v[1..].parse().expect("an instance number"))),
                v => Node::Value(v.parse().expect("a value number")),
            }).collect();
            if let Some(InstructionData::Load { arg, .. }) = Some(self.state.func.dfg.insts[inst]) {
                eprintln!("DEBUG   points {:?}", self.state.points(arg));
            }
            for &x in &nodes {
                for &y in &nodes {
                    if x != y {
                        eprintln!("DEBUG   probe {x:?} - {y:?} <= {:?}", self.state.tightest(x, y));
                    }
                }
            }
        }
        if let Some(index @ Node::Sum(_)) = place.index {
            let mut ours = Vec::new();
            self.sum_leaves(index, &mut ours, 4, &mut 0);
            eprintln!("DEBUG   leaves {ours:?}");
            let partners: Vec<Node> = self.state.sums.iter().filter(|s| !s.3).map(|s| node(s.0)).collect();
            for partner in partners {
                let mut theirs = Vec::new();
                self.sum_leaves(partner, &mut theirs, 4, &mut 0);
                if theirs.iter().any(|leaf| ours.contains(leaf)) {
                    eprintln!("DEBUG     vs {partner:?} {theirs:?}: ours-theirs {:?} graph {:?}", self.matched(&ours, &theirs, &mut FxHashMap::default()), self.state.tightest(index, partner));
                    if theirs.len() == ours.len() {
                        for &x in &ours {
                            let row: Vec<Option<i64>> = theirs.iter().map(|&y| self.state.tightest(x, y)).collect();
                            eprintln!("DEBUG       {x:?}: {row:?}");
                        }
                    }
                }
            }
        }
        if let Some(Node::Sum(id)) = place.index {
            let (a, b) = self.state.sum_parts(id);
            let sums = self.state.sums.clone();
            for (value, x, y, subtracted) in sums {
                if [x, y].iter().any(|&n| n == a || n == b) {
                    let at = node(value);
                    let (m, t) = if x == a || x == b { (if x == a { b } else { a }, y) } else { (if y == a { b } else { a }, x) };
                    eprintln!("DEBUG     mine {m:?} theirs {t:?}: t-m <= {:?} (most t {:?}, least m {:?}), m-t <= {:?}", self.state.tightest(t, m), self.state.most(t), self.state.least(m), self.state.tightest(m, t));
                    eprintln!("DEBUG   partner {value} = {x:?} {} {y:?}: sum-it <= {:?}, it-sum <= {:?}, it in [{:?}, {:?}]", if subtracted { "-" } else { "+" }, self.state.tightest(Node::Sum(id), at), self.state.tightest(at, Node::Sum(id)), self.state.least(at), self.state.most(at));
                }
            }
        }
        let mut nodes = Vec::new();
        if let Some(index) = place.index {
            nodes.push(index);
            if let Node::Sum(id) = index {
                let (a, b) = self.state.sum_parts(id);
                nodes.extend([a, b]);
            }
        }
        for n in nodes {
            let definition = match n {
                Node::Value(v) => match self.state.func.dfg.value_def(Value::from_u32(v)) {
                    ValueDef::Result(i, _) => self.state.func.dfg.display_inst(i).to_string(),
                    other => format!("{other:?}"),
                },
                _ => String::new(),
            };
            let exact = match n {
                Node::Value(v) => self.state.exact(Value::from_u32(v)),
                _ => true,
            };
            eprintln!("DEBUG   {n:?} exact {exact} in [{:?}, {:?}] from `{definition}`", self.state.least(n), self.state.most(n));
            if let Node::Value(v) = n
                && let ValueDef::Result(i, _) = self.state.func.dfg.value_def(Value::from_u32(v))
                && let InstructionData::Unary { opcode: Opcode::FcvtToSintSat, arg } = self.state.func.dfg.insts[i]
            {
                let near: Vec<(Node, i64)> = self.state.differences.reach(float(arg), false, 64).into_iter().chain(self.state.differences.reach(float(arg), true, 64)).take(12).collect();
                eprintln!("DEBUG     {arg} whole {} near {near:?}", self.state.whole(arg));
            }
        }
    }

    fn at_least(&mut self, place: Place, floor: i64) -> bool {
        match place.index {
            None => place.k >= floor,
            Some(index) if place.scale > 0 => {
                let need = i128::from(floor) - i128::from(place.k);
                let least = need.div_euclid(i128::from(place.scale)) + i128::from(need.rem_euclid(i128::from(place.scale)) != 0);
                i64::try_from(least).is_ok_and(|least| least <= 0 && self.holds(Node::Zero, index, least.checked_neg().unwrap_or(i64::MAX)) || least > 0 && self.holds(Node::Zero, index, -least))
            }
            Some(_) => false,
        }
    }

    fn within(&mut self, place: Place, size: i64, header: i64, stride: i64, limit: Node) -> bool {
        let reach = i128::from(place.k) + i128::from(size) - i128::from(header);
        match place.index {
            None => {
                if reach <= 0 {
                    return true;
                }
                let need = (reach + i128::from(stride) - 1) / i128::from(stride);
                i64::try_from(need).is_ok_and(|need| self.holds(Node::Zero, limit, -need))
            }
            Some(index) if place.scale == stride => {
                let slack = (-reach).div_euclid(i128::from(stride));
                i64::try_from(slack).is_ok_and(|slack| self.holds(index, limit, slack))
            }
            Some(index) => {
                let Some(most) = self.state.most(index) else { return false };
                let end = i128::from(place.scale) * i128::from(most) + reach;
                let need = (end + i128::from(stride) - 1).div_euclid(i128::from(stride));
                i64::try_from(need).is_ok_and(|need| self.holds(Node::Zero, limit, -need))
            }
        }
    }

    fn header_field(&self, layout: &ArrayLayout, k: i64) -> Option<HeaderField> {
        match k {
            0 => Some(HeaderField::Refs),
            k if k == layout.length_offset as i64 => Some(HeaderField::Length),
            k if Some(k) == layout.capacity_offset.map(|c| c as i64) => Some(HeaderField::Capacity),
            24 if layout.header >= 32 => Some(HeaderField::Holds),
            _ => None,
        }
    }

    fn load(&mut self, inst: Inst, opcode: Opcode, out: Value, address: Value, flags: MemFlags, offset: Offset32) -> Result<(), Refusal> {
        let ty = self.ty(out);
        let size = match opcode {
            Opcode::Load => i64::from(ty.bytes()),
            Opcode::Uload8 | Opcode::Sload8 => 1,
            Opcode::Uload16 | Opcode::Sload16 => 2,
            Opcode::Uload32 | Opcode::Sload32 => 4,
            _ => return Err(self.refuse(Rule::Unruled, inst, "a load form no rule covers")),
        };
        let Some(points) = self.address(address, offset) else {
            return Err(self.refuse(Rule::Unruled, inst, "a load through an address with no provenance"));
        };
        if points.nullable() && !self.element_of_nullable(&points) {
            return Err(self.refuse(Rule::R17, inst, "a load through a pointer that may be null"));
        }
        self.flags_promised(inst, flags, &points, size)?;
        match points {
            Points::Array { instance, low, high, .. } => {
                let layout = self.state.layout(instance).clone();
                if low == high && low.index.is_none() && low.k < layout.header as i64 {
                    let field = self.header_field(&layout, low.k);
                    if size != 8 || ty != types::I64 || field.is_none() {
                        return Err(self.refuse(Rule::R13, inst, "a header load that is not one of its four words"));
                    }
                    let instance = self.state.current(instance);
                    match field {
                        Some(HeaderField::Length) => {
                            self.state.equate(node(out), Node::Length(instance), 0);
                            self.state.set_exact(out);
                        }
                        Some(HeaderField::Capacity) => {
                            self.state.equate(node(out), Node::Capacity(instance), 0);
                            self.state.set_exact(out);
                        }
                        _ => {}
                    }
                    return Ok(());
                }
                self.element_access(inst, instance, low, high, size, false)?;
                if let Ok(Some(element)) = held_at(&layout, low, high)
                    && size == 8
                {
                    let started = self.state.start_instance(element, out);
                    self.state.set_points(out, Some(Points::Array { instance: started, low: Place::at(0), high: Place::at(0), nullable: false }));
                } else {
                    self.narrow(out, opcode);
                }
            }
            Points::Mem { ty: memory, low, high, .. } => {
                if low != high {
                    return Err(self.refuse(Rule::R14, inst, "a load that may land on more than one field"));
                }
                if low == STATUS && Some(memory) == self.state_type() && !self.unfilled.is_empty() {
                    self.statuses.push((out, self.unfilled.clone()));
                }
                match &self.state.func.memory_types[memory] {
                    MemoryTypeData::Struct { .. } => {
                        let Some((field_ty, _, fact)) = self.field(memory, low, size) else {
                            return Err(self.refuse(Rule::R14, inst, "a load that is not of one field"));
                        };
                        if field_ty != ty && opcode == Opcode::Load {
                            return Err(self.refuse(Rule::R14, inst, "a field loaded at another type"));
                        }
                        if let Some(fact) = fact {
                            self.take_fact(out, &fact);
                        } else {
                            self.narrow(out, opcode);
                        }
                    }
                    MemoryTypeData::Memory { size: bytes } => {
                        if low < 0 || low + size > *bytes as i64 {
                            return Err(self.refuse(Rule::R14, inst, "a load past its memory"));
                        }
                        self.narrow(out, opcode);
                    }
                    MemoryTypeData::Empty => return Err(self.refuse(Rule::R14, inst, "a load from an empty memory type")),
                }
            }
            Points::Slot { slot, low, high } => {
                let bytes = i64::from(self.state.func.sized_stack_slots[slot].size);
                if low < 0 || high + size > bytes || low != high {
                    return Err(self.refuse(Rule::R15, inst, "a stack load outside its slot"));
                }
                if !self.stored(slot, low, size) {
                    return Err(self.refuse(Rule::R15, inst, "a stack load of bytes not stored on every path"));
                }
                if let Some(memory) = self.slot_type(slot) {
                    let Some((field_ty, _, fact)) = self.field(memory, low, size) else {
                        return Err(self.refuse(Rule::R14, inst, "a load that is not of one field"));
                    };
                    if field_ty != ty && opcode == Opcode::Load {
                        return Err(self.refuse(Rule::R14, inst, "a field loaded at another type"));
                    }
                    match fact {
                        Some(fact) => self.take_fact(out, &fact),
                        None => self.narrow(out, opcode),
                    }
                    return Ok(());
                }
                match self.stored_constant(slot, low, size) {
                    Some(value) if ty.is_int() => {
                        self.state.equate(node(out), Node::Zero, value);
                        self.state.set_exact(out);
                    }
                    _ => self.narrow(out, opcode),
                }
            }
        }
        Ok(())
    }

    fn narrow(&mut self, out: Value, opcode: Opcode) {
        let (low, high): (i64, i64) = match opcode {
            Opcode::Uload8 => (0, 0xff),
            Opcode::Uload16 => (0, 0xffff),
            Opcode::Uload32 => (0, 0xffff_ffff),
            Opcode::Sload8 => (-0x80, 0x7f),
            Opcode::Sload16 => (-0x8000, 0x7fff),
            Opcode::Sload32 => (-0x8000_0000, 0x7fff_ffff),
            _ if self.ty(out).is_int() && self.ty(out).bits() < 64 => {
                let (low, high) = type_range(self.ty(out));
                (low as i64, high as i64)
            }
            _ if self.ty(out).is_int() => {
                self.state.set_exact(out);
                return;
            }
            _ => return,
        };
        self.state.bound(Node::Zero, node(out), -low);
        self.state.bound(node(out), Node::Zero, high);
        self.state.set_exact(out);
    }

    pub fn take_fact(&mut self, out: Value, fact: &Fact) {
        match fact {
            Fact::ArrayPointer { layout, offset, nullable, .. } => {
                let instance = self.state.start_instance(layout.clone(), out);
                self.state.set_points(out, Some(Points::Array { instance, low: Place::at(*offset), high: Place::at(*offset), nullable: *nullable }));
            }
            Fact::Mem { ty, min_offset, max_offset, nullable } => {
                self.state.set_points(out, Some(Points::Mem { ty: *ty, low: *min_offset as i64, high: *max_offset as i64, nullable: *nullable }));
            }
            Fact::DynamicRange { min, max, .. } if min.base.is_none() && max.base.is_none() => {
                self.state.bound(Node::Zero, node(out), min.offset.checked_neg().unwrap_or(i64::MAX));
                self.state.bound(node(out), Node::Zero, max.offset);
                self.state.set_exact(out);
            }
            Fact::Range { min, max, .. } => {
                if let (Ok(min), Ok(max)) = (i64::try_from(*min), i64::try_from(*max)) {
                    self.state.bound(Node::Zero, node(out), -min);
                    self.state.bound(node(out), Node::Zero, max);
                    self.state.set_exact(out);
                }
            }
            _ => {}
        }
    }

    fn stored(&self, slot: StackSlot, offset: i64, size: i64) -> bool {
        (offset..offset + size).all(|byte| {
            self.state.stored.iter().any(|stored| stored.slot == slot && stored.offset <= byte && byte < stored.offset + stored.size)
        })
    }

    fn stored_constant(&self, slot: StackSlot, offset: i64, size: i64) -> Option<i64> {
        self.state
            .stored
            .iter()
            .rev()
            .find(|stored| stored.slot == slot && stored.offset <= offset && offset < stored.offset + stored.size)
            .filter(|stored| stored.offset == offset && stored.size == size)
            .and_then(|stored| stored.value)
    }

    fn store(&mut self, inst: Inst, opcode: Opcode, value: Value, address: Value, flags: MemFlags, offset: Offset32) -> Result<(), Refusal> {
        let size = match opcode {
            Opcode::Store => i64::from(self.ty(value).bytes()),
            Opcode::Istore8 => 1,
            Opcode::Istore16 => 2,
            Opcode::Istore32 => 4,
            _ => return Err(self.refuse(Rule::Unruled, inst, "a store form no rule covers")),
        };
        if let Some(Points::Slot { .. }) = self.state.points(value) {
            return Err(self.refuse(Rule::R15, inst, "a stack slot's address stored into memory"));
        }
        let Some(points) = self.address(address, offset) else {
            return Err(self.refuse(Rule::Unruled, inst, "a store through an address with no provenance"));
        };
        if points.nullable() && !self.element_of_nullable(&points) {
            return Err(self.refuse(Rule::R17, inst, "a store through a pointer that may be null"));
        }
        self.flags_promised(inst, flags, &points, size)?;
        match points {
            Points::Array { instance, low, high, .. } => {
                if self.state.lent(instance) && past_refs(&low, self.state.layout(instance)) {
                    return Err(self.refuse(Rule::R27, inst, "a store into a block the function was lent"));
                }
                let layout = self.state.layout(instance).clone();
                if low == high && low.index.is_none() && low.k < layout.header as i64 {
                    return self.header_store(inst, instance, &layout, low.k, value, size);
                }
                self.element_access(inst, instance, low, high, size, true)?;
                match held_at(&layout, low, high) {
                    Ok(Some(element)) if !self.handle_meets(value, &element) => {
                        return Err(self.refuse(Rule::R12, inst, "a value stored into an array of arrays that is not an array of its layout"));
                    }
                    Err(UnknownSlot) => return Err(self.refuse(Rule::R12, inst, "a store into a tuple at a slot that may hold a handle")),
                    _ => {}
                }
            }
            Points::Mem { ty, low, high, .. } => {
                if low != high {
                    return Err(self.refuse(Rule::R14, inst, "a store that may land on more than one field"));
                }
                match &self.state.func.memory_types[ty] {
                    MemoryTypeData::Struct { .. } => {
                        let Some((_, readonly, fact)) = self.field(ty, low, size) else {
                            return Err(self.refuse(Rule::R14, inst, "a store that is not of one field"));
                        };
                        if readonly {
                            return Err(self.refuse(Rule::R14, inst, "a store into a read-only field"));
                        }
                        if let Some(fact) = fact
                            && !self.meets(value, &fact)
                        {
                            return Err(self.refuse(Rule::R14, inst, format!("a store that does not meet its field's fact {fact}")));
                        }
                    }
                    MemoryTypeData::Memory { size: bytes } => {
                        if low < 0 || low + size > *bytes as i64 {
                            return Err(self.refuse(Rule::R14, inst, "a store past its memory"));
                        }
                    }
                    MemoryTypeData::Empty => return Err(self.refuse(Rule::R14, inst, "a store into an empty memory type")),
                }
            }
            Points::Slot { slot, low, high } => {
                let bytes = i64::from(self.state.func.sized_stack_slots[slot].size);
                if low < 0 || high + size > bytes || low != high {
                    return Err(self.refuse(Rule::R15, inst, "a stack store outside its slot"));
                }
                if let Some(memory) = self.slot_type(slot) {
                    let Some((_, _, fact)) = self.field(memory, low, size) else {
                        return Err(self.refuse(Rule::R14, inst, "a store that is not of one field"));
                    };
                    if let Some(fact) = fact
                        && !self.meets(value, &fact)
                    {
                        return Err(self.refuse(Rule::R14, inst, format!("a store that does not meet its field's fact {fact}")));
                    }
                }
                let constant = self.state.constant(value);
                self.state.stored.push(Stored { slot, offset: low, size, value: constant });
            }
        }
        Ok(())
    }

    fn handle_meets(&mut self, value: Value, layout: &ArrayLayout) -> bool {
        match self.state.points(value).cloned() {
            Some(Points::Array { instance, low, high, nullable: false }) => low == high && low == Place::at(0) && self.fits(instance, layout),
            _ => false,
        }
    }

    fn header_store(&mut self, inst: Inst, instance: u32, layout: &ArrayLayout, k: i64, value: Value, size: i64) -> Result<(), Refusal> {
        if size != 8 {
            return Err(self.refuse(Rule::R13, inst, "a header store that is not one of its four words"));
        }
        match self.header_field(layout, k) {
            Some(HeaderField::Length) => {
                let instance = self.state.current(instance);
                let shortest = layout.shortest.min(i64::MAX as u64) as i64;
                let within = self.settled(value)
                    && self.holds(Node::Zero, node(self.resolve(value)), -shortest)
                    && self.holds(node(self.resolve(value)), Node::Capacity(instance), 0);
                if !within {
                    return Err(self.refuse(Rule::R13, inst, "a length stored that the capacity does not bound"));
                }
                self.state.regenerate(instance, node(self.resolve(value)));
                Ok(())
            }
            Some(HeaderField::Refs) => match self.inline_retain(instance, value) {
                true => Ok(()),
                false => Err(self.refuse(Rule::R13, inst, "a store into refs that is not the inline retain")),
            },
            Some(HeaderField::Holds) if self.state.constant(value) == Some(crate::EVERY) && layout.stride == 8 && layout.element().is_some() => Ok(()),
            Some(HeaderField::Holds) => Err(self.refuse(Rule::R13, inst, "a store into the holds word of anything but EVERY into an array of arrays")),
            Some(HeaderField::Capacity) => Err(self.refuse(Rule::R13, inst, "a store into the capacity")),
            None => Err(self.refuse(Rule::R13, inst, "a store into the header that is not one of its words")),
        }
    }

    fn inline_retain(&self, instance: u32, value: Value) -> bool {
        let func = self.state.func;
        let Some(InstructionData::Binary { opcode: Opcode::Iadd, args: [a, b] }) = defined_by(func, value) else {
            return false;
        };
        let loaded = match (self.state.constant(*a), self.state.constant(*b)) {
            (_, Some(1)) => *a,
            (Some(1), _) => *b,
            _ => return false,
        };
        let Some(InstructionData::Load { opcode: Opcode::Load, arg, offset, .. }) = defined_by(func, loaded) else {
            return false;
        };
        let Some(Points::Array { instance: read, low, high, .. }) = self.address(*arg, *offset) else {
            return false;
        };
        read == instance && low == high && low == Place::at(0)
    }

    fn stack_address(&mut self, inst: Inst, out: Value, slot: StackSlot, offset: Offset32) -> Result<(), Refusal> {
        let data = &self.state.func.sized_stack_slots[slot];
        let k = i64::from(offset);
        if k < 0 || k > i64::from(data.size) {
            return Err(self.refuse(Rule::R15, inst, "a stack address outside its slot"));
        }
        if let Some(fact) = &data.fact
            && !matches!(fact, Fact::Mem { min_offset: 0, max_offset: 0, .. })
        {
            return Err(self.refuse(Rule::R15, inst, "a stack slot states a fact that is not a memory type at its start"));
        }
        if k == 0
            && let Some(layout) = self.frame_block(slot)
        {
            let instance = self.state.start_frame(layout, out, slot);
            self.state.set_points(out, Some(Points::Array { instance, low: Place::at(0), high: Place::at(0), nullable: false }));
            return Ok(());
        }
        self.state.set_points(out, Some(Points::Slot { slot, low: k, high: k }));
        Ok(())
    }

    fn frame_block(&self, slot: StackSlot) -> Option<ArrayLayout> {
        let size = i64::from(self.state.func.sized_stack_slots[slot].size);
        let word = |at: i64| self.stored_constant(slot, at, 8);
        let (refs, length, capacity, holds) = (word(0)?, word(8)?, word(16)?, word(24)?);
        let stride = crate::define::plain_stride(holds)?;
        if !(refs == 1 && length == capacity && length >= 0 && 32 + stride * length <= size && self.stored(slot, 0, 32 + stride * length)) {
            return None;
        }
        Some(ArrayLayout {
            header: 32,
            stride: stride as u32,
            length_offset: 8,
            capacity_offset: Some(16),
            longest: length as u64,
            shortest: length as u64,
            elements: Elements::Values,
        })
    }

    fn call(&mut self, inst: Inst, callee: cranelift_codegen::ir::FuncRef, arguments: &[Value], results: &[Value]) -> Result<(), Refusal> {
        let func = self.state.func;
        let signature = &func.dfg.signatures[func.dfg.ext_funcs[callee].signature];
        if signature.params.len() != arguments.len() {
            return Err(self.refuse(Rule::R19, inst, "a call with as many arguments as its signature does not take"));
        }
        self.unfilled.clear();
        match self.callees.callee(func, callee) {
            Callee::Compiled => {
                for &argument in arguments {
                    match self.state.points(argument).cloned() {
                        Some(Points::Slot { .. }) => return Err(self.refuse(Rule::R15, inst, "a stack slot's address passed to a compiled call")),
                        Some(Points::Array { instance, .. }) if self.state.instances[instance as usize].frame.is_some() => {
                            return Err(self.refuse(Rule::R15, inst, "a frame block passed to a compiled call"));
                        }
                        _ => {}
                    }
                }
            }
            Callee::Runtime(None) => return Err(self.refuse(Rule::R2, inst, "a runtime symbol missing from the runtime's table")),
            Callee::Runtime(Some(entry)) => {
                if entry.params.len() != arguments.len() {
                    return Err(self.refuse(Rule::R19, inst, "a runtime entry called with as many arguments as its table entry does not take"));
                }
                for (k, (&argument, &param)) in arguments.iter().zip(&entry.params).enumerate() {
                    self.runtime_argument(inst, k, argument, param, arguments)?;
                }
                if let (Some(at), Some(&result)) = (entry.vouches, results.first())
                    && let Some(count) = arguments.get(at).and_then(|&n| self.state.constant(n))
                {
                    self.vouched.push((result, count));
                }
            }
        }
        for (k, (&argument, param)) in arguments.iter().zip(&signature.params).enumerate() {
            if let Some(fact) = &param.fact {
                if matches!(fact, Fact::ArrayPointer { counted: Some(_), .. }) {
                    return Err(self.refuse(Rule::R1, inst, "a parameter may not be counted"));
                }
                if !self.meets(argument, fact) {
                    return Err(self.refuse(Rule::R20, inst, format!("argument {k} does not meet {fact}")));
                }
            }
        }
        let lengths: Vec<Option<u32>> = arguments
            .iter()
            .map(|&argument| match self.state.points(argument) {
                Some(Points::Array { instance, .. }) => Some(self.state.current(*instance)),
                _ => None,
            })
            .collect();
        let failing = results.len() == 2 && signature.returns.len() == 2 && signature.returns[1].fact.is_none() && signature.returns[0].fact.is_some();
        if std::env::var_os("COUNT_IR_DEBUG").is_some() {
            eprintln!("DEBUG call {} returns {:?} failing {failing}", func.dfg.display_inst(inst), signature.returns.iter().map(|r| r.fact.clone()).collect::<Vec<_>>());
        }
        for (&result, ret) in results.iter().zip(&signature.returns) {
            let Some(fact) = &ret.fact else { continue };
            match failing {
                true => self.pending.push(Pending { flag: results[1], result, fact: fact.clone(), arguments: arguments.to_vec(), lengths: lengths.clone() }),
                false => self.returned(result, fact, arguments, &lengths),
            }
        }
        Ok(())
    }

    fn indirect(&mut self, inst: Inst, signature: cranelift_codegen::ir::SigRef, values: &[Value]) -> Result<(), Refusal> {
        let func = self.state.func;
        let (target, arguments) = values.split_first().expect("an indirect call has a target");
        let target = self.resolve(*target);
        let Some(&(_, count)) = self.vouched.iter().find(|&&(t, _)| t == target) else {
            return Err(self.refuse(Rule::R22, inst, "an indirect call's target no runtime entry vouches for"));
        };
        if !self.unequal(target, 0) {
            return Err(self.refuse(Rule::R22, inst, "an indirect call's target not shown not zero"));
        }
        let signature = &func.dfg.signatures[signature];
        let shaped = signature.params.len() == arguments.len()
            && i64::try_from(arguments.len()).is_ok_and(|n| n == count + 1)
            && signature.params.iter().chain(&signature.returns).all(|p| p.value_type == types::I64)
            && signature.params.iter().skip(1).chain(&signature.returns).all(|p| p.fact.is_none())
            && signature.params.first().is_some_and(|p| matches!(p.fact, Some(Fact::Mem { ty, min_offset: 0, max_offset: 0, nullable: false }) if Some(ty) == self.state_type()))
            && signature.returns.len() == 1;
        if !shaped {
            return Err(self.refuse(Rule::R22, inst, "an indirect call whose signature is not the one its target was compiled with"));
        }
        if !matches!(self.state.points(arguments[0]), Some(Points::Mem { ty, low: 0, high: 0, nullable: false }) if Some(*ty) == self.state_type()) {
            return Err(self.refuse(Rule::R22, inst, "an indirect call not given the call state first"));
        }
        for (k, &argument) in arguments.iter().enumerate().skip(1) {
            self.runtime_argument(inst, k, argument, Param::Box, arguments)?;
        }
        Ok(())
    }

    fn byte_count(&mut self, bytes: Bytes, arguments: &[Value], whole: i64) -> Option<i64> {
        match bytes {
            Bytes::Fixed(n) => Some(n),
            Bytes::Whole => Some(whole),
            Bytes::Argument(k, scale) => {
                let count = *arguments.get(k)?;
                (self.settled(count) && self.least(count).is_some_and(|least| least >= 0)).then_some(())?;
                self.most(count)?.checked_mul(scale)
            }
        }
    }

    fn state_type(&self) -> Option<MemoryType> {
        match self.state.func.signature.params.first()?.fact.as_ref()? {
            Fact::Mem { ty, .. } => Some(*ty),
            _ => None,
        }
    }

    fn runtime_argument(&mut self, inst: Inst, k: usize, argument: Value, param: Param, arguments: &[Value]) -> Result<(), Refusal> {
        let points = self.state.points(argument).cloned();
        let frame = |checker: &Self, instance: u32| checker.state.instances[instance as usize].frame.is_some();
        match param {
            Param::Value | Param::Box => match points {
                Some(Points::Slot { .. }) => Err(self.refuse(Rule::R15, inst, format!("a stack slot's address passed as argument {k}, which the entry does not read through"))),
                Some(Points::Array { instance, .. }) if frame(self, instance) => Err(self.refuse(Rule::R15, inst, format!("a frame block passed as argument {k}"))),
                _ => Ok(()),
            },
            Param::State => match points {
                Some(Points::Mem { ty, low: 0, high: 0, nullable: false }) if Some(ty) == self.state_type() => Ok(()),
                _ => Err(self.refuse(Rule::R16, inst, format!("argument {k} is not the call state"))),
            },
            Param::Releases if points.is_none() && self.state.constant(argument) == Some(0) => Ok(()),
            Param::Array | Param::Releases | Param::Unshares => match points {
                Some(Points::Array { instance, low, high, nullable }) if low == high && low == Place::at(0) => {
                    if frame(self, instance) && param != Param::Unshares {
                        return Err(self.refuse(Rule::R15, inst, format!("a frame block passed as argument {k} to an entry other than unshare")));
                    }
                    if param == Param::Releases && self.state.lent(instance) {
                        return Err(self.refuse(Rule::R26, inst, format!("argument {k} is a block the function was lent")));
                    }
                    match nullable && param != Param::Releases {
                        true => Err(self.refuse(Rule::R17, inst, format!("argument {k} may be null"))),
                        false => Ok(()),
                    }
                }
                _ => Err(self.refuse(Rule::R16, inst, format!("argument {k} is not an array's handle"))),
            },
            Param::Reads(bytes) | Param::Writes(bytes) | Param::Fills(bytes) if bytes != Bytes::Whole && self.byte_count(bytes, arguments, 0) == Some(0) => Ok(()),
            Param::Reads(bytes) | Param::Writes(bytes) | Param::Fills(bytes) => {
                let write = !matches!(param, Param::Reads(_));
                match points {
                    Some(Points::Slot { slot, low, high }) => {
                        let size = i64::from(self.state.func.sized_stack_slots[slot].size);
                        let Some(n) = self.byte_count(bytes, arguments, size - low) else {
                            return Err(self.refuse(Rule::R16, inst, format!("argument {k}'s byte count is not shown")));
                        };
                        if low != high || low < 0 || low + n > size {
                            return Err(self.refuse(Rule::R15, inst, format!("argument {k} reaches outside its slot")));
                        }
                        match param {
                            Param::Reads(_) if !self.stored(slot, low, n) => Err(self.refuse(Rule::R15, inst, format!("argument {k} is read in bytes not stored on every path"))),
                            Param::Reads(_) => Ok(()),
                            Param::Writes(_) => {
                                self.state.stored.push(Stored { slot, offset: low, size: n, value: None });
                                Ok(())
                            }
                            _ => {
                                self.unfilled.push(Stored { slot, offset: low, size: n, value: None });
                                Ok(())
                            }
                        }
                    }
                    Some(Points::Mem { ty, low, high, nullable: false }) => {
                        let size = match &self.state.func.memory_types[ty] {
                            MemoryTypeData::Memory { size } | MemoryTypeData::Struct { size, .. } => *size as i64,
                            MemoryTypeData::Empty => 0,
                        };
                        let Some(n) = self.byte_count(bytes, arguments, size - high) else {
                            return Err(self.refuse(Rule::R16, inst, format!("argument {k}'s byte count is not shown")));
                        };
                        if low < 0 || high + n > size {
                            return Err(self.refuse(Rule::R14, inst, format!("argument {k} reaches outside its memory")));
                        }
                        if write && let MemoryTypeData::Struct { fields, .. } = &self.state.func.memory_types[ty]
                            && fields.iter().any(|f| f.readonly && (f.offset as i64) < high + n && low < f.offset as i64 + i64::from(f.ty.bytes()))
                        {
                            return Err(self.refuse(Rule::R14, inst, format!("argument {k} is written over a read-only field")));
                        }
                        Ok(())
                    }
                    Some(Points::Array { instance, .. }) if write && self.state.lent(instance) => {
                        Err(self.refuse(Rule::R27, inst, format!("argument {k} is written in a block the function was lent")))
                    }
                    Some(Points::Array { instance, low, high, nullable: false }) => match bytes {
                        Bytes::Argument(at, scale) => {
                            let count = arguments[at];
                            let nonnegative = self.settled(count) && self.least(count).is_some_and(|least| least >= 0);
                            let extent = self.linear(count).and_then(|place| match place.index {
                                Some(index) => Some(Place { index: Some(index), scale: place.scale.checked_mul(scale)?, k: place.k.checked_mul(scale)? }),
                                None => Some(Place::at(place.k.checked_mul(scale)?)),
                            });
                            let end = extent.and_then(|extent| self.combined(high, extent, false));
                            let terms_nonnegative = extent.is_some_and(|extent| {
                                extent.k >= 0 && extent.index.is_none_or(|index| self.state.least(index).is_some_and(|least| least >= 0))
                            });
                            let nonnegative = nonnegative || terms_nonnegative;
                            if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                                eprintln!("DEBUG region {}: extent {extent:?} least {:?} end {end:?}", self.state.func.dfg.display_inst(inst), extent.and_then(|e| e.index).and_then(|i| self.state.least(i)));
                            }
                            match (nonnegative, end) {
                                (true, Some(end)) => self.element_access(inst, instance, low, end, 0, write),
                                _ => Err(self.refuse(Rule::R16, inst, format!("argument {k}'s byte count is not shown inside its array"))),
                            }
                        }
                        Bytes::Fixed(n) => self.element_access(inst, instance, low, high, n, write),
                        Bytes::Whole => Err(self.refuse(Rule::R16, inst, format!("argument {k} is a whole region, and an array's is its length"))),
                    },
                    _ => Err(self.refuse(Rule::R16, inst, format!("argument {k} is not memory the entry may touch"))),
                }
            }
        }
    }

    pub fn returned(&mut self, result: Value, fact: &Fact, arguments: &[Value], lengths: &[Option<u32>]) {
        self.take_fact(result, fact);
        let Fact::ArrayPointer { counted: Some(counted), .. } = fact else { return };
        let Some(Points::Array { instance, .. }) = self.state.points(result).cloned() else { return };
        let instance = self.state.current(instance);
        match *counted {
            Counted::Argument(k) => {
                if let Some(&argument) = arguments.get(usize::from(k)) {
                    self.state.equate(Node::Length(instance), node(self.resolve(argument)), 0);
                }
            }
            Counted::ArrayAt(k) | Counted::Grown(k) => {
                if let Some(Some(other)) = lengths.get(usize::from(k)) {
                    self.state.equate(Node::Length(instance), Node::Length(*other), 0);
                }
                if matches!(counted, Counted::Grown(_)) {
                    self.state.bound(Node::Length(instance), Node::Capacity(instance), -1);
                }
            }
        }
    }

    fn filled(&mut self, status: Value) {
        let fills: Vec<Stored> = self.statuses.iter().filter(|(v, _)| *v == status).flat_map(|(_, fills)| fills.clone()).collect();
        self.state.stored.extend(fills);
    }

    pub fn apply_all(&mut self, atoms: &[Atom]) {
        for _ in 0..3 {
            let before = self.state.differences.mark();
            for &atom in atoms {
                self.apply(atom);
            }
            if self.state.differences.mark() == before {
                break;
            }
        }
    }

    pub fn apply(&mut self, atom: Atom) {
        match atom {
            Atom::Int { cc, lhs, rhs } => self.compare(cc, lhs, rhs),
            Atom::Float { cc, lhs, rhs } => self.float_compare(cc, lhs, rhs),
            Atom::NoOverflow(flag) => {
                let func = self.state.func;
                let ValueDef::Result(inst, _) = func.dfg.value_def(flag) else { return };
                let InstructionData::Binary { opcode, args: [a, b] } = func.dfg.insts[inst] else { return };
                let sum = func.dfg.inst_results(inst)[0];
                if !self.state.no_overflow.contains(&flag) {
                    self.state.no_overflow.push(flag);
                }
                if self.valid(a) && self.valid(b) && !self.state.exact(sum) {
                    self.register_sum(sum, a, b, opcode == Opcode::SsubOverflow);
                }
            }
            Atom::Certified(product) => {
                let func = self.state.func;
                if !self.state.certified.contains(&product) {
                    self.state.certified.push(product);
                }
                if self.state.exact(product) {
                    return;
                }
                if let Some(InstructionData::Binary { args: [a, b], .. }) = defined_by(func, product).cloned()
                    && self.valid(a)
                    && self.valid(b)
                {
                    self.exact_product(product, a, b);
                }
            }
            Atom::NonZero(value) => {
                let value = self.resolve(value);
                if let Some(points) = self.state.points(value).cloned()
                    && points.nullable()
                {
                    self.state.set_points(value, Some(points.not_null()));
                }
                self.state.unequal.push((node(value), 0));
                if self.state.exact(value) && self.least(value).is_some_and(|l| l >= 0) {
                    self.state.bound(Node::Zero, node(value), -1);
                }
            }
            Atom::IsZero(value) => {
                let value = self.resolve(value);
                self.filled(value);
                if self.state.exact(value) {
                    self.state.equate(node(value), Node::Zero, 0);
                }
                let resolved: Vec<Pending> = self.pending.iter().filter(|p| self.resolve(p.flag) == value).cloned().collect();
                for pending in resolved {
                    self.returned(pending.result, &pending.fact, &pending.arguments, &pending.lengths);
                }
            }
        }
    }

    fn compare(&mut self, cc: IntCC, lhs: Value, rhs: Value) {
        let (lhs, rhs) = (self.resolve(lhs), self.resolve(rhs));
        if self.state.points(lhs).is_some() || self.state.points(rhs).is_some() {
            return;
        }
        if cc == IntCC::NotEqual {
            for (one, other) in [(lhs, rhs), (rhs, lhs)] {
                if let Some(c) = self.state.constant(other) {
                    self.state.unequal.push((node(one), c));
                }
            }
        }
        if !self.ty(lhs).is_int() || !self.ty(rhs).is_int() {
            return;
        }
        let (x, y) = (node(lhs), node(rhs));
        for side in [x, y] {
            if self.state.sums.iter().any(|&(out, ..)| node(out) == side) && !self.state.compared.contains(&side) {
                self.state.compared.push(side);
            }
        }
        let nonnegative = |checker: &mut Self, n: Node| checker.holds(Node::Zero, n, 0);
        match cc {
            IntCC::SignedLessThan => self.state.bound(x, y, -1),
            IntCC::SignedLessThanOrEqual => self.state.bound(x, y, 0),
            IntCC::SignedGreaterThan => self.state.bound(y, x, -1),
            IntCC::SignedGreaterThanOrEqual => self.state.bound(y, x, 0),
            IntCC::Equal => {
                self.state.equate(x, y, 0);
                for (status, other) in [(lhs, rhs), (rhs, lhs)] {
                    if self.state.constant(other) == Some(0) {
                        self.filled(status);
                    }
                }
            }
            IntCC::NotEqual => {
                if let Some(c) = self.state.constant(rhs) {
                    self.state.unequal.push((x, c));
                }
                if let Some(c) = self.state.constant(lhs) {
                    self.state.unequal.push((y, c));
                }
            }
            IntCC::UnsignedLessThan | IntCC::UnsignedLessThanOrEqual => {
                let strict = i64::from(cc == IntCC::UnsignedLessThan);
                if nonnegative(self, y) {
                    self.state.bound(Node::Zero, x, 0);
                    self.state.bound(x, y, -strict);
                } else if std::env::var_os("COUNT_IR_DEBUG").is_some() {
                    eprintln!("DEBUG ult {lhs} < {rhs} with {rhs} not shown nonnegative: {:?}", self.state.tightest(Node::Zero, y));
                }
            }
            IntCC::UnsignedGreaterThan | IntCC::UnsignedGreaterThanOrEqual => {
                let strict = i64::from(cc == IntCC::UnsignedGreaterThan);
                if nonnegative(self, x) {
                    self.state.bound(Node::Zero, y, 0);
                    self.state.bound(y, x, -strict);
                }
            }
        }
        if matches!(cc, IntCC::Equal) {
            for (a, b) in [(lhs, rhs), (rhs, lhs)] {
                if let Some(c) = self.state.constant(b)
                    && let Some(points) = self.state.points(a).cloned()
                    && c == 0
                {
                    let _ = points;
                }
            }
        }
    }

    fn float_compare(&mut self, cc: FloatCC, lhs: Value, rhs: Value) {
        let (lhs, rhs) = (self.resolve(lhs), self.resolve(rhs));
        let (x, y) = (float(lhs), float(rhs));
        let (below, above, strict) = match cc {
            FloatCC::LessThan => (x, y, true),
            FloatCC::LessThanOrEqual => (x, y, false),
            FloatCC::GreaterThan => (y, x, true),
            FloatCC::GreaterThanOrEqual => (y, x, false),
            FloatCC::Equal => {
                self.state.equate(x, y, 0);
                for (known, other) in [(lhs, rhs), (rhs, lhs)] {
                    if self.settled(known) && !self.state.exact(other) {
                        self.state.equate(node(other), node(known), 0);
                        self.state.set_exact(other);
                    } else if self.state.exact(known) && self.state.exact(other) {
                        self.state.equate(node(other), node(known), 0);
                    }
                }
                for (one, other) in [(lhs, rhs), (rhs, lhs)] {
                    if let Some(&(_, int)) = self.state.conversions.iter().find(|&&(f, _)| f == one)
                        && !self.state.conversions.iter().any(|&(f, _)| f == other)
                    {
                        self.state.conversions.push((other, int));
                    }
                }
                if self.state.whole(lhs) {
                    self.state.set_whole(rhs);
                }
                if self.state.whole(rhs) {
                    self.state.set_whole(lhs);
                }
                self.translate(lhs, rhs, false);
                self.translate(rhs, lhs, false);
                return;
            }
            _ => return,
        };
        self.state.bound(below, above, if strict { -1 } else { 0 });
        let (low, high) = match cc {
            FloatCC::LessThan | FloatCC::LessThanOrEqual => (lhs, rhs),
            _ => (rhs, lhs),
        };
        if self.settled(low) && self.settled(high) {
            self.state.bound(node(low), node(high), if strict { -1 } else { 0 });
        }
        self.translate(low, high, strict);
    }

    fn translate(&mut self, low: Value, high: Value, strict: bool) {
        let conversion = |checker: &Self, v: Value| checker.state.conversions.iter().find(|&&(f, _)| f == v).map(|&(_, i)| i);
        let constant = |checker: &Self, v: Value| -> Option<f64> {
            let bits = checker.state.float_constants().iter().copied().find(|&bits| checker.state.holds(float(v), Node::FloatConst(bits), 0) && checker.state.holds(Node::FloatConst(bits), float(v), 0))?;
            Some(f64::from_bits(bits))
        };
        let (mut ints_low, mut ints_high) = (conversion(self, low), conversion(self, high));
        if ints_low.is_some() != ints_high.is_some() {
            let conversions = self.state.conversions.clone();
            for (f, int) in conversions {
                if ints_high.is_none() && self.state.holds(float(high), float(f), 0) {
                    ints_high = Some(int);
                } else if ints_low.is_none() && self.state.holds(float(f), float(low), 0) {
                    ints_low = Some(int);
                }
            }
        }
        match (ints_low, ints_high) {
            (Some(i), Some(j)) => {
                if strict {
                    self.state.bound(node(i), node(j), -1);
                } else if self.exactly_floated(i) {
                    self.state.bound(node(i), node(j), 0);
                }
            }
            (None, Some(j)) => {
                if let Some(c) = constant(self, low)
                    && c.fract() == 0.0
                    && c.abs() <= EXACT_FLOAT as f64
                {
                    let c = c as i64;
                    self.state.bound(Node::Zero, node(j), -(c + i64::from(strict)));
                }
            }
            (Some(i), None) => {
                if let Some(c) = constant(self, high)
                    && c.fract() == 0.0
                    && c.abs() <= EXACT_FLOAT as f64
                {
                    let c = c as i64;
                    self.state.bound(node(i), Node::Zero, c - i64::from(strict));
                }
            }
            (None, None) => {}
        }
    }
}

fn past_refs(low: &Place, layout: &ArrayLayout) -> bool {
    match low.index {
        None => low.k >= 8,
        Some(_) => low.k >= layout.header as i64,
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    match b {
        0 => a.abs(),
        _ => gcd(b, a % b),
    }
}

struct UnknownSlot;

fn held_at(layout: &ArrayLayout, low: Place, high: Place) -> Result<Option<ArrayLayout>, UnknownSlot> {
    let Elements::Tuple(slots) = &layout.elements else {
        return Ok(layout.element());
    };
    let at = low.k - layout.header as i64;
    match (low == high && low.index.is_none() && at >= 0 && at % 8 == 0, slots.iter().any(Option::is_some)) {
        (true, _) => Ok(slots.get((at / 8) as usize).cloned().flatten()),
        (false, false) => Ok(None),
        (false, true) => Err(UnknownSlot),
    }
}

enum HeaderField {
    Refs,
    Length,
    Capacity,
    Holds,
}

fn element_sized(scale: i64) -> bool {
    matches!(scale, 1 | 2 | 4 | 8 | 16)
}

pub fn plain_stride(holds: i64) -> Option<i64> {
    let code = (holds as u64) >> 58;
    match ((holds as u64) & ((1 << 58) - 1), code) {
        (0, 0) => Some(8),
        (0, 1 | 2) => Some(1),
        (0, 3 | 4) => Some(2),
        (0, 5 | 6) => Some(4),
        (0, 7) => Some(16),
        _ => None,
    }
}

fn joined_points(a: &Points, b: &Points) -> Option<Points> {
    match (a, b) {
        (Points::Array { instance: ia, low: la, high: ha, nullable: na }, Points::Array { instance: ib, low: lb, high: hb, nullable: nb })
            if ia == ib && la.index.is_none() && lb.index.is_none() && ha.index.is_none() && hb.index.is_none() =>
        {
            Some(Points::Array { instance: *ia, low: Place::at(la.k.min(lb.k)), high: Place::at(ha.k.max(hb.k)), nullable: *na || *nb })
        }
        (Points::Mem { ty: ta, low: la, high: ha, nullable: na }, Points::Mem { ty: tb, low: lb, high: hb, nullable: nb }) if ta == tb => {
            Some(Points::Mem { ty: *ta, low: *la.min(lb), high: *ha.max(hb), nullable: *na || *nb })
        }
        _ => None,
    }
}

fn resumed(stored: &str) -> String {
    format!(
        "
function %f(i64 ! mem(mt0, 0, 0)) -> i64 {{
    ss0 = explicit_slot 16, align = 16
    ss1 = explicit_slot 16, align = 16
    mt0 = struct 8 {{ 0: i64 }}
    sig0 = (i64, i64, i64, i64) -> i64
    fn0 = %acord_resume sig0
block0(v0: i64):
    v1 = iconst.i64 0
    {stored}
    v4 = stack_addr.i64 ss0
    v5 = stack_addr.i64 ss1
    v6 = call fn0(v0, v1, v4, v5)
    return v1
}}
"
    )
}

#[sapling::seed(runtime_argument)]
fn a_slot_the_runtime_reads_whole_is_accepted_once_every_byte_of_it_is_stored() -> Result<(), String> {
    crate::accepted(&resumed("v2 = stack_addr.i64 ss0\n    store notrap v1, v2\n    v3 = stack_addr.i64 ss0+8\n    store notrap v1, v3"))
}

#[sapling::breaks(a_slot_the_runtime_reads_whole_is_accepted_once_every_byte_of_it_is_stored)]
fn a_slot_the_runtime_reads_whole_with_its_second_half_unstored() -> Result<(), String> {
    crate::accepted(&resumed("v2 = stack_addr.i64 ss0\n    store notrap v1, v2"))
}

fn settled(load_first: bool) -> String {
    let (before, after) = match load_first {
        true => ("v6 = load.i64 notrap aligned v3", "v8 = iconst.i64 0"),
        false => ("v8 = iconst.i64 0", "v6 = load.i64 notrap aligned v3"),
    };
    format!(
        "
function %f(i64 ! mem(mt0, 0, 0)) -> i64 {{
    ss0 = explicit_slot 16, align = 16
    mt0 = struct 8 {{ 0: i64 }}
    sig0 = (i64, i64) -> i64
    fn0 = %acord_settle sig0
block0(v0: i64):
    v3 = stack_addr.i64 ss0
    v4 = call fn0(v0, v3)
    v5 = load.i64 notrap aligned v0
    {before}
    brif v5, block2, block1

block1:
    {after}
    return v6

block2:
    v7 = iconst.i64 0
    return v7
}}
"
    )
}

#[sapling::seed(filled)]
fn an_out_slot_the_runtime_fills_is_read_on_the_edge_where_the_status_shows_it_succeeded() -> Result<(), String> {
    crate::accepted(&settled(false))
}

#[sapling::breaks(an_out_slot_the_runtime_fills_is_read_on_the_edge_where_the_status_shows_it_succeeded)]
fn an_out_slot_read_before_the_status_is_tested() -> Result<(), String> {
    crate::accepted(&settled(true))
}

fn divided(divisor: &str) -> String {
    format!(
        "
function %f(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp eq v1, v2
    v4 = iconst.i64 1
    v5 = select v3, v4, v1
    v6 = srem v0, {divisor}
    return v6
}}
"
    )
}

#[sapling::seed(divide)]
fn a_divisor_the_select_replaces_when_zero_is_shown_not_zero() -> Result<(), String> {
    crate::accepted(&divided("v5"))
}

#[sapling::breaks(a_divisor_the_select_replaces_when_zero_is_shown_not_zero)]
fn the_divisor_before_the_select() -> Result<(), String> {
    crate::accepted(&divided("v1"))
}

fn released(name: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0)) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = %{name} sig0
block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}}
"
    )
}

#[sapling::seed(call)]
fn a_runtime_call_is_accepted_when_the_table_has_its_entry() -> Result<(), String> {
    crate::accepted(&released("acord_arr_release"))
}

#[sapling::breaks(a_runtime_call_is_accepted_when_the_table_has_its_entry)]
fn a_runtime_call_to_a_symbol_the_table_lacks() -> Result<(), String> {
    crate::accepted(&released("acord_arr_forget"))
}

fn multiplied_before_the_check(factor: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {factor}
    v3 = imul v1, v2
    v4 = iconst.i64 0
    v5 = icmp slt v1, v4
    brif v5, block2, block1

block1:
    v6 = load.i64 notrap aligned v0+8
    v7 = icmp slt v1, v6
    brif v7, block3, block2

block2:
    return v4

block3:
    v8 = iconst.i64 3
    v9 = ishl v3, v8
    v10 = iadd v0, v9
    v11 = load.i64 notrap aligned v10+32
    return v11
}}
"
    )
}

#[sapling::seed(multiply)]
fn a_product_by_one_is_its_operand_even_before_the_operand_is_bounded() -> Result<(), String> {
    crate::accepted(&multiplied_before_the_check(1))
}

#[sapling::breaks(a_product_by_one_is_its_operand_even_before_the_operand_is_bounded)]
fn a_product_by_two_under_the_same_check() -> Result<(), String> {
    crate::accepted(&multiplied_before_the_check(2))
}

fn bounded_by_a_product_made_twice(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), f64, f64, i64) -> i64 {{
block0(v0: i64, v1: f64, v2: f64, v3: i64):
    v4 = load.i64 notrap aligned v0+8
    v5 = fcvt_from_sint.f64 v4
    v6 = fmul v1, v2
    v7 = fcmp le v6, v5
    v8 = iconst.i64 0
    v9 = icmp sge v3, v8
    v10 = band v7, v9
    brif v10, block1, block2

block1:
    v11 = fcvt_from_sint.f64 v3
    v12 = fmul {second}
    v13 = fcmp lt v11, v12
    brif v13, block3, block2

block2:
    return v8

block3:
    v14 = iconst.i64 3
    v15 = ishl v3, v14
    v16 = iadd v0, v15
    v17 = load.i64 notrap aligned v16+32
    return v17
}}
"
    )
}

#[sapling::seed(binary)]
fn a_float_product_made_twice_of_the_same_operands_is_one_value() -> Result<(), String> {
    crate::accepted(&bounded_by_a_product_made_twice("v2, v1"))
}

#[sapling::breaks(a_float_product_made_twice_of_the_same_operands_is_one_value)]
fn a_second_product_of_other_operands() -> Result<(), String> {
    crate::accepted(&bounded_by_a_product_made_twice("v1, v1"))
}

fn under_a_difference_made_twice(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = load.i64 notrap aligned v0+8
    v4 = iconst.i64 1
    v5 = isub v1, v4
    v6 = icmp sle v5, v3
    v7 = iconst.i64 0
    v8 = icmp sge v2, v7
    v9 = band v6, v8
    brif v9, block1, block2

block1:
    v10 = iconst.i64 {second}
    v11 = isub v1, v10
    v12 = icmp slt v2, v11
    brif v12, block3, block2

block2:
    return v7

block3:
    v13 = iconst.i64 3
    v14 = ishl v2, v13
    v15 = iadd v0, v14
    v16 = load.i64 notrap aligned v15+32
    return v16
}}
"
    )
}

#[sapling::seed(binary)]
fn an_integer_difference_made_twice_of_the_same_operands_is_one_value() -> Result<(), String> {
    crate::accepted(&under_a_difference_made_twice("1"))
}

#[sapling::breaks(an_integer_difference_made_twice_of_the_same_operands_is_one_value)]
fn a_second_difference_by_another_constant() -> Result<(), String> {
    crate::accepted(&under_a_difference_made_twice("0"))
}

fn read_from_null(count: i64) -> String {
    format!(
        "
function %f() -> i64 {{
    sig0 = (i64, i64) -> i64
    fn0 = %acord_arr_from_seq sig0
block0:
    v0 = iconst.i64 0
    v1 = iconst.i64 {count}
    v2 = call fn0(v0, v1)
    return v2
}}
"
    )
}

#[sapling::seed(runtime_argument)]
fn a_region_of_no_bytes_may_start_anywhere() -> Result<(), String> {
    crate::accepted(&read_from_null(0))
}

#[sapling::breaks(a_region_of_no_bytes_may_start_anywhere)]
fn a_region_of_one_cell_read_from_null() -> Result<(), String> {
    crate::accepted(&read_from_null(1))
}

fn stored_at_two_scales(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 4 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = load.i64 notrap aligned v0+8
    v7 = iconst.i64 0
    v19 = iconst.i64 64
    v8 = icmp ult v1, v19
    v9 = icmp ult v2, v19
    v11 = band v8, v9
    brif v11, block3, block2

block3:
    v4 = iconst.i64 4
    v5 = imul v2, v4
    v6 = iadd v1, v5
    v10 = icmp slt v6, v3
    brif v10, block1, block2

block1:
    v13 = iconst.i64 2
    v14 = ishl v1, v13
    v15 = iadd v0, v14
    {second}
    v17 = iadd v15, v16
    istore32 notrap aligned v1, v17+32
    return v7

block2:
    return v7
}}
"
    )
}

#[sapling::seed(pointer_sum)]
fn a_pointer_moved_by_indexes_of_two_scales_is_placed_at_the_finer_one() -> Result<(), String> {
    crate::accepted(&stored_at_two_scales("v16 = ishl v5, v13"))
}

#[sapling::breaks(a_pointer_moved_by_indexes_of_two_scales_is_placed_at_the_finer_one)]
fn an_index_finer_than_the_element_is_not_placed() -> Result<(), String> {
    crate::accepted(&stored_at_two_scales("v18 = iconst.i64 1\n    v16 = ishl v2, v18"))
}

fn divided_by_a_select_of_a_value_shown_not_zero(guard: &str) -> String {
    format!(
        "
function %f(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp {guard} v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 -1
    v5 = icmp eq v1, v4
    v6 = iconst.i64 1
    v7 = select v5, v6, v1
    v8 = sdiv v0, v7
    return v8

block2:
    return v2
}}
"
    )
}

#[sapling::seed(select)]
fn a_select_whose_arms_are_both_shown_not_zero_is_not_zero() -> Result<(), String> {
    crate::accepted(&divided_by_a_select_of_a_value_shown_not_zero("ne"))
}

#[sapling::breaks(a_select_whose_arms_are_both_shown_not_zero_is_not_zero)]
fn a_select_with_an_arm_that_may_be_zero() -> Result<(), String> {
    crate::accepted(&divided_by_a_select_of_a_value_shown_not_zero("sge"))
}

fn read_a_row_start(rows: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 4 * len at 8 cap at 16 from 16 up to 0x10, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {rows}
    v3 = icmp ult v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 4
    v5 = ishl v1, v4
    v6 = iadd v0, v5
    v7 = sload32.i64 notrap aligned v6+32
    return v7

block2:
    v8 = iconst.i64 0
    return v8
}}
"
    )
}

#[sapling::seed(within)]
fn an_index_at_a_scale_above_the_stride_reaches_only_as_far_as_its_greatest_value() -> Result<(), String> {
    crate::accepted(&read_a_row_start(4))
}

#[sapling::breaks(an_index_at_a_scale_above_the_stride_reaches_only_as_far_as_its_greatest_value)]
fn a_row_start_one_row_past_the_array() -> Result<(), String> {
    crate::accepted(&read_a_row_start(5))
}

fn read_at_half_a_counter(shift: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 4 up to 0x4, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 8
    v3 = icmp ult v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 {shift}
    v5 = sshr v1, v4
    v6 = iconst.i64 3
    v7 = ishl v5, v6
    v8 = iadd v0, v7
    v9 = load.i64 notrap aligned v8+32
    return v9

block2:
    v10 = iconst.i64 0
    return v10
}}
"
    )
}

#[sapling::seed(shift_right)]
fn a_right_shift_lies_between_its_operands_bounds_shifted() -> Result<(), String> {
    crate::accepted(&read_at_half_a_counter(1))
}

#[sapling::breaks(a_right_shift_lies_between_its_operands_bounds_shifted)]
fn a_shift_too_small_for_the_array() -> Result<(), String> {
    crate::accepted(&read_at_half_a_counter(0))
}

fn read_through_a_tuple_slot(slot: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 2 up to 0x2 of tuple(value, (32 + 1 * len at 8 cap at 16 up to 0x100 of text)), 0)) -> i64 {{
block0(v0: i64):
    v1 = load.i64 notrap aligned v0+{slot}
    v2 = load.i64 notrap aligned v1+8
    return v2
}}
"
    )
}

#[sapling::seed(load)]
fn a_tuple_slot_that_holds_a_handle_loads_an_array_of_its_layout() -> Result<(), String> {
    crate::accepted(&read_through_a_tuple_slot(40))
}

#[sapling::breaks(a_tuple_slot_that_holds_a_handle_loads_an_array_of_its_layout)]
fn a_tuple_slot_that_holds_a_value_loads_no_pointer() -> Result<(), String> {
    crate::accepted(&read_through_a_tuple_slot(32))
}

fn read_at_a_clipped_index(low: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 8 up to 0x8, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {low}
    v3 = iconst.i64 7
    v4 = icmp slt v1, v2
    v5 = icmp sgt v1, v3
    v6 = select v5, v3, v1
    v7 = select v4, v2, v6
    v8 = iconst.i64 3
    v9 = ishl v7, v8
    v10 = iadd v0, v9
    v11 = load.i64 notrap aligned v10+32
    return v11
}}
"
    )
}

#[sapling::seed(select)]
fn a_clip_by_two_selects_lies_between_its_limits() -> Result<(), String> {
    crate::accepted(&read_at_a_clipped_index(0))
}

#[sapling::breaks(a_clip_by_two_selects_lies_between_its_limits)]
fn a_clip_whose_lower_limit_is_below_the_array() -> Result<(), String> {
    crate::accepted(&read_at_a_clipped_index(-1))
}

fn read_past_a_cancelled_term(keep: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 24 up to 0x18, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = iconst.i64 0
    v4 = iconst.i64 22
    v5 = icmp ult v1, v4
    v6 = icmp ult v2, v4
    v7 = band v5, v6
    brif v7, block1, block2

block1:
    v8 = iconst.i64 23
    v9 = isub v8, v1
    v10 = isub v9, v2
    v11 = iadd {keep}, v10
    v12 = iconst.i64 3
    v13 = ishl v11, v12
    v14 = iadd v0, v13
    v15 = load.i64 notrap aligned v14+32
    return v15

block2:
    return v3
}}
"
    )
}

#[sapling::seed(register_sum)]
fn a_sum_is_bounded_by_its_terms_after_equal_terms_cancel() -> Result<(), String> {
    crate::accepted(&read_past_a_cancelled_term("v1"))
}

#[sapling::breaks(a_sum_is_bounded_by_its_terms_after_equal_terms_cancel)]
fn a_sum_whose_terms_do_not_cancel() -> Result<(), String> {
    crate::accepted(&read_past_a_cancelled_term("v10"))
}

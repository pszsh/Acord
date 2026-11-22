use cranelift_codegen::ir::condcodes::{CondCode, FloatCC, IntCC};
use cranelift_codegen::ir::{Function, InstructionData, Opcode, Value, ValueDef};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Atom {
    Int { cc: IntCC, lhs: Value, rhs: Value },
    Float { cc: FloatCC, lhs: Value, rhs: Value },
    NoOverflow(Value),
    Certified(Value),
    NonZero(Value),
    IsZero(Value),
}

pub fn defined_by(func: &Function, value: Value) -> Option<&InstructionData> {
    match func.dfg.value_def(func.dfg.resolve_aliases(value)) {
        ValueDef::Result(inst, _) => Some(&func.dfg.insts[inst]),
        _ => None,
    }
}

pub fn constant(func: &Function, value: Value) -> Option<i64> {
    match defined_by(func, value)? {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn certified_product(func: &Function, high: Value, sign: Value) -> Option<Value> {
    let InstructionData::Binary { opcode: Opcode::Smulhi, args: factors } = defined_by(func, high)? else {
        return None;
    };
    let InstructionData::Binary { opcode: Opcode::Sshr, args: [product, shift] } = defined_by(func, sign)? else {
        return None;
    };
    (constant(func, *shift)? == 63).then_some(())?;
    let InstructionData::Binary { opcode: Opcode::Imul, args: multiplied } = defined_by(func, *product)? else {
        return None;
    };
    let same = |a: [Value; 2], b: [Value; 2]| {
        let resolve = |v: Value| func.dfg.resolve_aliases(v);
        let (a, b) = ([resolve(a[0]), resolve(a[1])], [resolve(b[0]), resolve(b[1])]);
        a == b || a == [b[1], b[0]]
    };
    same(*factors, *multiplied).then_some(func.dfg.resolve_aliases(*product))
}

fn overflow_flag(func: &Function, value: Value) -> bool {
    let value = func.dfg.resolve_aliases(value);
    match func.dfg.value_def(value) {
        ValueDef::Result(inst, 1) => matches!(func.dfg.insts[inst].opcode(), Opcode::SaddOverflow | Opcode::SsubOverflow),
        _ => false,
    }
}

pub fn when_true(func: &Function, value: Value, atoms: &mut Vec<Atom>) {
    let value = func.dfg.resolve_aliases(value);
    match defined_by(func, value) {
        Some(InstructionData::IntCompare { cond, args: [lhs, rhs], .. }) => {
            atoms.push(Atom::Int { cc: *cond, lhs: *lhs, rhs: *rhs });
            if *cond == IntCC::Equal
                && let Some(product) = certified_product(func, *lhs, *rhs).or_else(|| certified_product(func, *rhs, *lhs))
            {
                atoms.push(Atom::Certified(product));
            }
        }
        Some(InstructionData::FloatCompare { cond, args: [lhs, rhs], .. }) => atoms.push(Atom::Float { cc: *cond, lhs: *lhs, rhs: *rhs }),
        Some(InstructionData::Binary { opcode: Opcode::Band, args: [a, b] }) => {
            when_true(func, *a, atoms);
            when_true(func, *b, atoms);
        }
        Some(InstructionData::Binary { opcode: Opcode::Bxor, args: [a, b] }) => match (constant(func, *b), constant(func, *a)) {
            (Some(1), _) if overflow_flag(func, *a) => atoms.push(Atom::NoOverflow(func.dfg.resolve_aliases(*a))),
            (_, Some(1)) if overflow_flag(func, *b) => atoms.push(Atom::NoOverflow(func.dfg.resolve_aliases(*b))),
            _ => atoms.push(Atom::NonZero(value)),
        },
        Some(InstructionData::UnaryImm { opcode: Opcode::Iconst, .. }) => {}
        _ => atoms.push(Atom::NonZero(value)),
    }
}

pub fn when_false(func: &Function, value: Value, atoms: &mut Vec<Atom>) {
    let value = func.dfg.resolve_aliases(value);
    match defined_by(func, value) {
        Some(InstructionData::IntCompare { cond, args: [lhs, rhs], .. }) => atoms.push(Atom::Int { cc: cond.complement(), lhs: *lhs, rhs: *rhs }),
        Some(InstructionData::FloatCompare { cond, args: [lhs, rhs], .. }) => {
            if let Some(cc) = unordered_complement(*cond) {
                atoms.push(Atom::Float { cc, lhs: *lhs, rhs: *rhs });
            }
        }
        Some(InstructionData::Binary { opcode: Opcode::Bxor, args: [a, b] }) if constant(func, *b) == Some(1) && overflow_flag(func, *a) => {}
        Some(InstructionData::Binary { opcode: Opcode::Bor, args: [a, b] }) => {
            when_false(func, *a, atoms);
            when_false(func, *b, atoms);
        }
        Some(InstructionData::Binary { opcode: Opcode::Band, .. }) => {}
        _ => {
            if overflow_flag(func, value) {
                atoms.push(Atom::NoOverflow(value));
            }
            atoms.push(Atom::IsZero(value));
        }
    }
}

fn unordered_complement(cc: FloatCC) -> Option<FloatCC> {
    match cc {
        FloatCC::UnorderedOrLessThan => Some(FloatCC::GreaterThanOrEqual),
        FloatCC::UnorderedOrLessThanOrEqual => Some(FloatCC::GreaterThan),
        FloatCC::UnorderedOrGreaterThan => Some(FloatCC::LessThanOrEqual),
        FloatCC::UnorderedOrGreaterThanOrEqual => Some(FloatCC::LessThan),
        FloatCC::NotEqual => Some(FloatCC::Equal),
        _ => None,
    }
}

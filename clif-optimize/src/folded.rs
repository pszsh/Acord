use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{types, Function, Inst, InstBuilder, InstructionData, Opcode, Value, ValueDef};

enum Folded {
    Checked(i64, bool),
    Plain(i64),
}

fn constant(func: &Function, v: Value) -> Option<i64> {
    let v = func.dfg.resolve_aliases(v);
    if func.dfg.value_type(v) != types::I64 {
        return None;
    }
    let ValueDef::Result(inst, _) = func.dfg.value_def(v) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn fold(opcode: Opcode, a: i64, b: i64) -> Option<Folded> {
    let (x, y) = (a as u64, b as u64);
    let high = |product: i128| (product >> 64) as i64;
    Some(match opcode {
        Opcode::SaddOverflow => Folded::Checked(a.overflowing_add(b).0, a.overflowing_add(b).1),
        Opcode::SsubOverflow => Folded::Checked(a.overflowing_sub(b).0, a.overflowing_sub(b).1),
        Opcode::SmulOverflow => Folded::Checked(a.overflowing_mul(b).0, a.overflowing_mul(b).1),
        Opcode::UaddOverflow => Folded::Checked(x.overflowing_add(y).0 as i64, x.overflowing_add(y).1),
        Opcode::UsubOverflow => Folded::Checked(x.overflowing_sub(y).0 as i64, x.overflowing_sub(y).1),
        Opcode::UmulOverflow => Folded::Checked(x.overflowing_mul(y).0 as i64, x.overflowing_mul(y).1),
        Opcode::Smulhi => Folded::Plain(high(a as i128 * b as i128)),
        Opcode::Umulhi => Folded::Plain(high((x as u128 * y as u128) as i128)),
        _ => return None,
    })
}

fn foldable(func: &Function, inst: Inst) -> Option<Folded> {
    let InstructionData::Binary { opcode, args } = func.dfg.insts[inst] else { return None };
    fold(opcode, constant(func, args[0])?, constant(func, args[1])?)
}

pub fn fold_constants(func: &mut Function) -> usize {
    let mut found = Vec::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            if let Some(folded) = foldable(func, inst) {
                found.push((inst, folded));
            }
        }
    }
    for (inst, folded) in &found {
        let old: Vec<Value> = func.dfg.inst_results(*inst).to_vec();
        let mut pos = FuncCursor::new(func).at_inst(*inst);
        let new = match *folded {
            Folded::Checked(r, past) => vec![pos.ins().iconst(types::I64, r), pos.ins().iconst(types::I8, i64::from(past))],
            Folded::Plain(r) => vec![pos.ins().iconst(types::I64, r)],
        };
        func.dfg.detach_inst_results(*inst);
        for (dest, src) in old.into_iter().zip(new) {
            func.dfg.change_to_alias(dest, src);
        }
        func.layout.remove_inst(*inst);
    }
    found.len()
}

fn folded_in(text: &str) -> Result<(usize, usize), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let folded = fold_constants(&mut func);
    let left = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::SaddOverflow).count();
    Ok((folded, left))
}

fn folds_once(text: &str, what: &str) -> Result<(), String> {
    let got = folded_in(text);
    match got == Ok((1, 0)) {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?} (folded, checked adds left), wanted Ok((1, 0))")),
    }
}

#[sapling::seed(fold_constants)]
fn a_checked_add_of_two_constants_becomes_a_constant_and_a_constant_flag() -> Result<(), String> {
    folds_once(
        "function u0:0() -> i64, i8 {\nblock0:\n    v0 = iconst.i64 3\n    v1 = iconst.i64 12\n    v2, v3 = sadd_overflow v0, v1\n    return v2, v3\n}\n",
        "3 + 12 checked",
    )
}

#[sapling::breaks(a_checked_add_of_two_constants_becomes_a_constant_and_a_constant_flag)]
fn a_checked_add_of_a_parameter_stays_checked() -> Result<(), String> {
    folds_once(
        "function u0:0(i64) -> i64, i8 {\nblock0(v0: i64):\n    v1 = iconst.i64 12\n    v2, v3 = sadd_overflow v0, v1\n    return v2, v3\n}\n",
        "a parameter + 12 checked",
    )
}

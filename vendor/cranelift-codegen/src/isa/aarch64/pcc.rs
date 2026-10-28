//! Proof-carrying code checking for AArch64 VCode.

use crate::ir::MemFlagsData;
use crate::ir::pcc::*;
use crate::ir::types::*;
use crate::isa::aarch64::inst::Inst;
use crate::isa::aarch64::inst::args::{Cond, ShiftOp};
use crate::isa::aarch64::inst::regs::zero_reg;
use crate::ir::condcodes::IntCC;
use crate::isa::aarch64::inst::args::CondBrKind;
use crate::isa::aarch64::inst::{ALUOp, ALUOp3, FPUOp2, FpuToIntOp, IntToFpuOp, MoveWideOp, OperandSize, ScalarSize};
use crate::isa::aarch64::inst::{AMode, ExtendOp};
use crate::machinst::Reg;
use crate::machinst::pcc::*;
use crate::machinst::{InsnIndex, VCode};
use crate::trace;

fn extend_fact(ctx: &FactContext, value: &Fact, mode: ExtendOp) -> Option<Fact> {
    match mode {
        ExtendOp::UXTB => ctx.uextend(value, 8, 64),
        ExtendOp::UXTH => ctx.uextend(value, 16, 64),
        ExtendOp::UXTW => ctx.uextend(value, 32, 64),
        ExtendOp::UXTX => Some(value.clone()),
        ExtendOp::SXTB => ctx.sextend(value, 8, 64),
        ExtendOp::SXTH => ctx.sextend(value, 16, 64),
        ExtendOp::SXTW => ctx.sextend(value, 32, 64),
        ExtendOp::SXTX => None,
    }
}

/// Flow-state between facts.
#[derive(Clone, Debug, Default)]
pub struct FactFlowState {
    compare: Option<(Operand, Operand)>,
    fcompare: Option<(u32, u32)>,
    test: Option<u32>,
    overflow: Option<u32>,
}

fn chosen_node(reg: Reg) -> Option<Node> {
    match reg == zero_reg() {
        true => Some(Node::Zero),
        false => index_of(reg).map(Node::Reg),
    }
}

fn decided_on(cond: Cond, compare: Option<(Operand, Operand)>) -> Option<Condition> {
    let (cc, (lhs, rhs)) = condition_code(cond).zip(compare)?;
    Some(Condition::Compare { cc, lhs, rhs })
}

fn overflow_condition(cond: Cond, overflow: Option<u32>) -> Option<Condition> {
    let sum = overflow?;
    match cond {
        Cond::Vs => Some(Condition::Overflows(sum)),
        Cond::Vc => Some(Condition::Fits(sum)),
        _ => None,
    }
}

fn float_condition(cond: Cond, fcompare: Option<(u32, u32)>) -> Option<Condition> {
    let (lhs, rhs) = fcompare?;
    Some(match cond {
        Cond::Mi => Condition::Float { strict: true, lhs, rhs },
        Cond::Ls => Condition::Float { strict: false, lhs, rhs },
        Cond::Gt => Condition::Float { strict: true, lhs: rhs, rhs: lhs },
        Cond::Ge => Condition::Float { strict: false, lhs: rhs, rhs: lhs },
        Cond::Eq => Condition::FloatEqual(lhs, rhs),
        _ => return None,
    })
}

fn expanded_f64(imm: u8) -> u64 {
    let sign = u64::from(imm >> 7);
    let b = u64::from((imm >> 6) & 1);
    let cd = u64::from((imm >> 4) & 0b11);
    let efgh = u64::from(imm & 0b1111);
    let exponent = ((1 - b) << 10) | (if b == 1 { 0b1111_1111 << 2 } else { 0 }) | cd;
    (sign << 63) | (exponent << 52) | (efgh << 48)
}

fn condition_code(cond: Cond) -> Option<IntCC> {
    Some(match cond {
        Cond::Eq => IntCC::Equal,
        Cond::Ne => IntCC::NotEqual,
        Cond::Hs => IntCC::UnsignedGreaterThanOrEqual,
        Cond::Lo => IntCC::UnsignedLessThan,
        Cond::Hi => IntCC::UnsignedGreaterThan,
        Cond::Ls => IntCC::UnsignedLessThanOrEqual,
        Cond::Ge => IntCC::SignedGreaterThanOrEqual,
        Cond::Lt => IntCC::SignedLessThan,
        Cond::Gt => IntCC::SignedGreaterThan,
        Cond::Le => IntCC::SignedLessThanOrEqual,
        _ => return None,
    })
}

fn register(reg: Reg) -> Option<Operand> {
    index_of(reg).map(Operand::Reg)
}

fn either(a: &Fact, b: &Fact) -> Option<Fact> {
    match (a, b) {
        (Fact::Range { bit_width: 64, min: a_min, max: a_max }, Fact::Range { bit_width: 64, min: b_min, max: b_max }) => Some(Fact::Range {
            bit_width: 64,
            min: (*a_min).min(*b_min),
            max: (*a_max).max(*b_max),
        }),
        _ => None,
    }
}

fn pointer_plus(ctx: &FactContext, vcode: &VCode<Inst>, rn: Reg, rm: Reg, scale: u32) -> Option<Fact> {
    let base = get_fact_or_default(vcode, rn, 64);
    if let Some(fact) = index_of(rm).and_then(|index| ctx.index(&base, index, scale)) {
        return Some(fact);
    }
    let index = get_fact_or_default(vcode, rm, 64);
    ctx.add(&base, &ctx.scale(&index, 64, scale)?, 64)
}

fn note_compare_set(ctx: &FactContext, rd: Reg, cond: Cond, compare: Option<(Operand, Operand)>) {
    if let (Some(out), Some(cc), Some((lhs, rhs))) = (index_of(rd), condition_code(cond), compare) {
        ctx.compared(out, vec![Condition::Compare { cc, lhs, rhs }]);
    }
}

fn note_compare_and(ctx: &FactContext, rd: Reg, rn: Reg, rm: Reg) {
    let held = |reg: Reg| index_of(reg).and_then(|index| ctx.conditions(index));
    if let (Some(out), Some(mut both), Some(right)) = (index_of(rd), held(rn), held(rm)) {
        both.extend(right);
        ctx.compared(out, both);
    }
}

fn equate(ctx: &FactContext, vcode: &VCode<Inst>, rd: Reg, rn: Option<Reg>, k: i64) {
    let Some(out) = index_of(rd) else {
        return;
    };
    if vcode.vreg_fact(rd.into()).is_some_and(|fact| matches!(fact, Fact::InArray { .. } | Fact::Mem { .. })) {
        return;
    }
    match rn {
        None => ctx.equate(out, None, k),
        Some(rn) => {
            if let Some(input) = index_of(rn) {
                ctx.equate(out, Some(input), k);
            }
        }
    }
}

pub(crate) fn check(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    inst_idx: InsnIndex,
    state: &mut FactFlowState,
) -> PccResult<()> {
    let inst = vcode[inst_idx].clone();
    trace!("Checking facts on inst: {:?}", inst);

    // We only persist flag state for one instruction, because we
    // can't exhaustively enumerate all flags-effecting ops; so take
    // the `cmp_state` here and perhaps use it below but don't let it
    // remain.
    let compare = state.compare.take();
    let fcompare = state.fcompare.take();
    let test = state.test.take();
    let overflow = state.overflow.take();
    trace!(" * with compare = {compare:?}, test = {test:?}");

    match inst {
        Inst::Args { .. } => {
            // Defs on the args have "axiomatic facts": we trust the
            // ABI code to pass through the values unharmed, so the
            // facts given to us in the CLIF should still be true.
            Ok(())
        }
        Inst::ULoad8 { rd, ref mem, flags }
        | Inst::SLoad8 { rd, ref mem, flags }
        | Inst::ULoad16 { rd, ref mem, flags }
        | Inst::SLoad16 { rd, ref mem, flags }
        | Inst::ULoad32 { rd, ref mem, flags }
        | Inst::SLoad32 { rd, ref mem, flags }
        | Inst::ULoad64 { rd, ref mem, flags } => {
            let access_ty = inst.mem_type().unwrap();
            check_load(ctx, Some(rd.to_reg()), flags, mem, vcode, access_ty)
        }
        Inst::FpuLoad64 { rd, mem: AMode::Const { addr }, flags } if !flags.checked() => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Ok(bytes)) = (index_of(rd.to_reg()), <[u8; 8]>::try_from(vcode.constant_bytes(addr))) {
                ctx.float_const(out, u64::from_le_bytes(bytes));
            }
            Ok(())
        }
        Inst::FpuLoad16 { rd, ref mem, flags }
        | Inst::FpuLoad32 { rd, ref mem, flags }
        | Inst::FpuLoad64 { rd, ref mem, flags }
        | Inst::FpuLoad128 { rd, ref mem, flags } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            let access_ty = inst.mem_type().unwrap();
            check_load(ctx, None, flags, mem, vcode, access_ty)
        }
        Inst::LoadP64 { rt, rt2, flags, .. }
        | Inst::FpuLoadP64 { rt, rt2, flags, .. }
        | Inst::FpuLoadP128 { rt, rt2, flags, .. } => {
            ensure_no_fact(vcode, rt.to_reg())?;
            ensure_no_fact(vcode, rt2.to_reg())?;
            refuse_checked(flags)
        }
        Inst::VecLoadReplicate {
            rd, rn, flags, size, ..
        } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            check_load_addr(ctx, None, flags, rn, vcode, size.lane_size().ty())
        }
        Inst::LoadAcquire {
            access_ty,
            rt,
            rn,
            flags,
        } => check_load_addr(ctx, Some(rt.to_reg()), flags, rn, vcode, access_ty),

        Inst::AtomicRMWLoop {
            ty,
            flags,
            addr,
            oldval,
            scratch1,
            scratch2,
            ..
        } => {
            ensure_no_fact(vcode, oldval.to_reg())?;
            ensure_no_fact(vcode, scratch1.to_reg())?;
            ensure_no_fact(vcode, scratch2.to_reg())?;
            check_load_addr(ctx, None, flags, addr, vcode, ty)?;
            check_store_addr(ctx, flags, addr, vcode, ty)
        }
        Inst::AtomicCASLoop {
            ty,
            flags,
            addr,
            oldval,
            scratch,
            ..
        } => {
            ensure_no_fact(vcode, oldval.to_reg())?;
            ensure_no_fact(vcode, scratch.to_reg())?;
            check_load_addr(ctx, None, flags, addr, vcode, ty)?;
            check_store_addr(ctx, flags, addr, vcode, ty)
        }
        Inst::AtomicRMW {
            rt, rn, ty, flags, ..
        } => {
            ensure_no_fact(vcode, rt.to_reg())?;
            check_load_addr(ctx, None, flags, rn, vcode, ty)?;
            check_store_addr(ctx, flags, rn, vcode, ty)
        }
        Inst::AtomicCAS {
            rd, rn, ty, flags, ..
        } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            check_load_addr(ctx, None, flags, rn, vcode, ty)?;
            check_store_addr(ctx, flags, rn, vcode, ty)
        }

        Inst::Store8 { rd, ref mem, flags }
        | Inst::Store16 { rd, ref mem, flags }
        | Inst::Store32 { rd, ref mem, flags }
        | Inst::Store64 { rd, ref mem, flags } => {
            let access_ty = inst.mem_type().unwrap();
            check_store(ctx, Some(rd), flags, mem, vcode, access_ty)
        }
        Inst::FpuStore16 { ref mem, flags, .. }
        | Inst::FpuStore32 { ref mem, flags, .. }
        | Inst::FpuStore64 { ref mem, flags, .. }
        | Inst::FpuStore128 { ref mem, flags, .. } => {
            let access_ty = inst.mem_type().unwrap();
            check_store(ctx, None, flags, mem, vcode, access_ty)
        }
        Inst::StoreP64 { flags, .. }
        | Inst::FpuStoreP64 { flags, .. }
        | Inst::FpuStoreP128 { flags, .. } => refuse_checked(flags),
        Inst::StoreRelease {
            access_ty,
            rn,
            flags,
            ..
        } => check_store_addr(ctx, flags, rn, vcode, access_ty),

        Inst::AluRRR {
            alu_op: alu_op @ (ALUOp::Add | ALUOp::AddS),
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
        } if rd.to_reg() != zero_reg() => {
            check_output(ctx, vcode, rd, &[rn, rm], |vcode| {
                let summed = pointer_plus(ctx, vcode, rn, rm, 1).or_else(|| pointer_plus(ctx, vcode, rm, rn, 1));
                clamp_range(ctx, 64, 64, summed)
            })?;
            let pointer = vcode.vreg_fact(rd.to_reg().into()).is_some_and(|fact| matches!(fact, Fact::InArray { .. } | Fact::Mem { .. }));
            if let (false, Some(out), Some(a), Some(b)) = (pointer, index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.summed(out, Node::Reg(a), Node::Reg(b), false);
                if a == b {
                    ctx.scaled(out, a, 2);
                }
            }
            if alu_op == ALUOp::AddS {
                state.overflow = index_of(rd.to_reg());
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: ALUOp::Add | ALUOp::AddS,
            size,
            rd,
            rn,
            rm,
        } => check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| {
            clamp_range(
                ctx,
                64,
                size.bits().into(),
                ctx.add(rn, rm, size.bits().into()),
            )
        }),
        Inst::AluRRImm12 {
            alu_op: alu_op @ (ALUOp::SubS | ALUOp::AddS),
            size: OperandSize::Size64,
            rd,
            rn,
            imm12,
        } if rd.to_reg() == zero_reg() => {
            let imm12: i64 = imm12.value().into();
            let rhs = if alu_op == ALUOp::SubS { imm12 } else { -imm12 };
            state.compare = register(rn).map(|lhs| (lhs, Operand::Imm(rhs)));
            Ok(())
        }
        Inst::AluRRImm12 {
            alu_op: alu_op @ (ALUOp::Add | ALUOp::AddS),
            size,
            rd,
            rn,
            imm12,
        } => {
            let imm12: i64 = imm12.value().into();
            check_unop(ctx, vcode, 64, rd, rn, |rn| {
                clamp_range(
                    ctx,
                    64,
                    size.bits().into(),
                    ctx.offset(&rn, size.bits().into(), imm12),
                )
            })?;
            if size == OperandSize::Size64 {
                equate(ctx, vcode, rd.to_reg(), Some(rn), imm12);
                if alu_op == ALUOp::AddS {
                    state.overflow = index_of(rd.to_reg());
                }
            }
            Ok(())
        }
        Inst::AluRRImm12 {
            alu_op: ALUOp::Sub,
            size,
            rd,
            rn,
            imm12,
        } => {
            let imm12: i64 = imm12.value().into();
            check_unop(ctx, vcode, 64, rd, rn, |rn| {
                clamp_range(
                    ctx,
                    64,
                    size.bits().into(),
                    ctx.offset(&rn, size.bits().into(), -imm12),
                )
            })?;
            if size == OperandSize::Size64 {
                equate(ctx, vcode, rd.to_reg(), Some(rn), -imm12);
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: ALUOp::Sub,
            size,
            rd,
            rn,
            rm,
        } => {
            check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| {
                if let Some(k) = rm.as_const(64) {
                    clamp_range(
                        ctx,
                        64,
                        size.bits().into(),
                        ctx.offset(rn, size.bits().into(), -(k as i64)),
                    )
                } else {
                    clamp_range(ctx, 64, size.bits().into(), None)
                }
            })?;
            if size == OperandSize::Size64
                && let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm))
            {
                ctx.summed(out, Node::Reg(a), Node::Reg(b), true);
            }
            Ok(())
        }
        Inst::AluRRRShift {
            alu_op: ALUOp::Add | ALUOp::AddS,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
            shiftop,
        } if shiftop.op() == ShiftOp::LSL && shiftop.amt().value() < 32 && has_fact(vcode, rn) => {
            let scale = 1u32 << shiftop.amt().value();
            check_output(ctx, vcode, rd, &[rn], |vcode| {
                clamp_range(ctx, 64, 64, pointer_plus(ctx, vcode, rn, rm, scale))
            })
        }
        Inst::AluRRRShift {
            alu_op: ALUOp::Add | ALUOp::AddS,
            size,
            rd,
            rn,
            rm,
            shiftop,
        } if shiftop.op() == ShiftOp::LSL && has_fact(vcode, rn) && has_fact(vcode, rm) => {
            check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| {
                let rm_shifted = fail_if_missing(ctx.shl(&rm, size.bits().into(), shiftop.amt().value().into()))?;
                clamp_range(ctx, 64, size.bits().into(), ctx.add(&rn, &rm_shifted, size.bits().into()))
            })
        }
        Inst::AluRRRExtend {
            alu_op: ALUOp::Add | ALUOp::AddS,
            size,
            rd,
            rn,
            rm,
            extendop,
        } if has_fact(vcode, rn) && has_fact(vcode, rm) => {
            check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| {
                let rm_extended = fail_if_missing(extend_fact(ctx, rm, extendop))?;
                clamp_range(
                    ctx,
                    64,
                    size.bits().into(),
                    ctx.add(&rn, &rm_extended, size.bits().into()),
                )
            })
        }
        Inst::AluRRImmShift {
            alu_op: ALUOp::Lsl,
            size: OperandSize::Size64,
            rd,
            rn,
            immshift,
        } if immshift.value() < 32 => {
            let amount = immshift.value();
            if has_fact(vcode, rn) {
                check_unop(ctx, vcode, 64, rd, rn, |rn| clamp_range(ctx, 64, 64, ctx.shl(&rn, 64, amount.into())))?;
            } else {
                check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            }
            if let (Some(out), Some(input)) = (index_of(rd.to_reg()), index_of(rn)) {
                ctx.scaled(out, input, 1 << amount);
            }
            Ok(())
        }
        Inst::AluRRImmShift {
            alu_op: ALUOp::Lsl,
            size,
            rd,
            rn,
            immshift,
        } if has_fact(vcode, rn) => check_unop(ctx, vcode, 64, rd, rn, |rn| {
            clamp_range(
                ctx,
                64,
                size.bits().into(),
                ctx.shl(&rn, size.bits().into(), immshift.value().into()),
            )
        }),
        Inst::Extend {
            rd,
            rn,
            signed: false,
            from_bits,
            to_bits,
        } if has_fact(vcode, rn) => check_unop(ctx, vcode, 64, rd, rn, |rn| {
            clamp_range(
                ctx,
                64,
                to_bits.into(),
                ctx.uextend(&rn, from_bits.into(), to_bits.into()),
            )
        }),

        Inst::AluRRR {
            alu_op: ALUOp::SubS,
            size,
            rd,
            rn,
            rm,
        } if rd.to_reg() == zero_reg() => {
            if size == OperandSize::Size64 {
                state.compare = register(rn).zip(register(rm));
            }
            Ok(())
        }

        Inst::AluRRImmLogic {
            alu_op: ALUOp::AndS,
            rd,
            rn,
            imml,
            ..
        } if rd.to_reg() == zero_reg() && imml.value() & 1 == 1 => {
            state.test = index_of(rn);
            Ok(())
        }

        Inst::AluRRR {
            alu_op: ALUOp::And,
            rd,
            rn,
            rm,
            size,
        } => {
            note_compare_and(ctx, rd.to_reg(), rn, rm);
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, size.bits().into(), None))
        }

        Inst::CSel { rd, rn, rm, cond } => {
            check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| Ok(either(rn, rm)))?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), chosen_node(rn), chosen_node(rm)) {
                ctx.chosen(out, a, b, 0, decided_on(cond, compare));
            }
            state.compare = compare;
            Ok(())
        }

        Inst::CSInc { rd, rn, rm, cond } => {
            check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| Ok(ctx.offset(rm, 64, 1).and_then(|rm| either(rn, &rm))))?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), chosen_node(rn), chosen_node(rm)) {
                ctx.chosen(out, a, b, 1, decided_on(cond, compare));
            }
            state.compare = compare;
            Ok(())
        }

        Inst::CSet { rd, cond } => {
            match (overflow_condition(cond, overflow).or_else(|| float_condition(cond, fcompare)), index_of(rd.to_reg())) {
                (Some(condition), Some(out)) => ctx.compared(out, vec![condition]),
                _ => note_compare_set(ctx, rd.to_reg(), cond, compare),
            }
            check_output(ctx, vcode, rd, &[], |_vcode| Ok(Some(Fact::Range { bit_width: 64, min: 0, max: 1 })))
        }

        Inst::FpuCmp { size: ScalarSize::Size64, rn, rm } => {
            state.fcompare = index_of(rn).zip(index_of(rm));
            Ok(())
        }

        Inst::FpuRRR { fpu_op: FPUOp2::Add, size: ScalarSize::Size64, rd, rn, rm } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.float_sum(out, a, b);
            }
            Ok(())
        }

        Inst::FpuRRR { fpu_op: FPUOp2::Sub, size: ScalarSize::Size64, rd, rn, rm } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.float_difference(out, a, b);
            }
            Ok(())
        }

        Inst::FpuToInt { op: FpuToIntOp::F64ToI64, rd, rn } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(from)) = (index_of(rd.to_reg()), index_of(rn)) {
                ctx.converted(out, from);
            }
            Ok(())
        }

        Inst::IntToFpu { op: IntToFpuOp::I64ToF64, rd, rn } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(from)) = (index_of(rd.to_reg()), index_of(rn)) {
                ctx.float_from_int(out, from);
            }
            Ok(())
        }

        Inst::FpuMoveFPImm { rd, imm, size: ScalarSize::Size64 } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let Some(out) = index_of(rd.to_reg()) {
                ctx.float_const(out, expanded_f64(imm.imm));
            }
            Ok(())
        }

        Inst::VecDupImm { rd, imm, invert: false, .. } if imm.imm == 0 && imm.shift == 0 && !imm.shift_ones => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let Some(out) = index_of(rd.to_reg()) {
                ctx.float_const(out, 0);
            }
            Ok(())
        }

        Inst::MovToFpu { rd, rn, size: ScalarSize::Size64 } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(bits)) = (index_of(rd.to_reg()), vcode.vreg_fact(rn.into()).and_then(|fact| fact.as_const(64))) {
                ctx.float_const(out, bits);
            }
            Ok(())
        }

        Inst::FpuMove64 { rd, rn } => {
            ensure_no_fact(vcode, rd.to_reg())?;
            if let (Some(out), Some(from)) = (index_of(rd.to_reg()), index_of(rn)) {
                ctx.float_copy(out, from);
            }
            Ok(())
        }

        Inst::CondBr {
            taken,
            not_taken,
            kind,
        } => {
            let condition = match kind {
                CondBrKind::Cond(cond) => match (overflow_condition(cond, overflow).or_else(|| float_condition(cond, fcompare)), condition_code(cond), compare, test) {
                    (Some(condition), ..) => Some(condition),
                    (None, Some(cc), Some((lhs, rhs)), _) => Some(Condition::Compare { cc, lhs, rhs }),
                    (None, Some(IntCC::NotEqual), None, Some(reg)) => Some(Condition::Holds(reg)),
                    (None, Some(IntCC::Equal), None, Some(reg)) => Some(Condition::Fails(reg)),
                    _ => None,
                },
                CondBrKind::NotZero(reg, _) => index_of(reg).map(Condition::Holds),
                CondBrKind::Zero(reg, _) => index_of(reg).map(Condition::Fails),
            };
            if let (Some(condition), Some(taken), Some(not_taken)) = (condition, taken.as_label(), not_taken.as_label()) {
                ctx.branch_on(taken.block(), not_taken.block(), condition);
            }
            Ok(())
        }

        Inst::Mov {
            size: OperandSize::Size64,
            rd,
            rm,
        } => {
            check_unop(ctx, vcode, 64, rd, rm, |rm| Ok(Some(rm.clone())))?;
            equate(ctx, vcode, rd.to_reg(), Some(rm), 0);
            Ok(())
        }

        Inst::AluRRImmLogic {
            alu_op: ALUOp::And,
            size,
            rd,
            rn,
            imml,
        } => {
            if imml.value() & 1 == 1
                && let (Some(out), Some(conditions)) = (index_of(rd.to_reg()), index_of(rn).and_then(|rn| ctx.conditions(rn)))
            {
                ctx.compared(out, conditions);
            }
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, size.bits().into(), None))?;
            if size == OperandSize::Size64
                && let (Some(out), Some(input)) = (index_of(rd.to_reg()), index_of(rn))
            {
                ctx.masked(out, input, imml.value());
            }
            Ok(())
        }

        Inst::AluRRImmLogic {
            alu_op: ALUOp::Eor,
            size,
            rd,
            rn,
            imml,
        } if imml.value() == 1 => {
            if let (Some(out), Some([condition])) = (index_of(rd.to_reg()), index_of(rn).and_then(|rn| ctx.conditions(rn)).as_deref()) {
                ctx.compared(out, vec![condition.negated()]);
            }
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, size.bits().into(), None))
        }

        Inst::AluRRImmLogic {
            alu_op: ALUOp::Orr,
            size,
            rd,
            rn,
            imml,
        } if rn == zero_reg() => {
            let constant = imml.value();
            check_constant(ctx, vcode, rd, size.bits().into(), constant)
        }

        Inst::AluRRRR {
            alu_op: ALUOp3::MAdd,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
            ra,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            let pointer = vcode.vreg_fact(ra.into()).is_some_and(|fact| matches!(fact, Fact::InArray { .. } | Fact::Mem { .. }));
            if let (false, Some(out), Some(a), Some(b)) = (pointer, index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                let added = (ra != zero_reg()).then(|| index_of(ra)).flatten();
                if ra == zero_reg() || added.is_some() {
                    ctx.multiplied(out, a, b, added);
                }
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: ALUOp::SMulH,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.high(out, a, b);
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: ALUOp::UMulH,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            if let (Some(out), Some(a), Some(b)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.unsigned_high(out, a, b);
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: alu_op @ (ALUOp::UDiv | ALUOp::SDiv),
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            if let (Some(out), Some(dividend), Some(divisor)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm)) {
                ctx.divided(out, dividend, divisor, alu_op == ALUOp::SDiv);
            }
            Ok(())
        }
        Inst::AluRRRR {
            alu_op: ALUOp3::MSub,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
            ra,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            if let (Some(out), Some(quotient), Some(divisor), Some(dividend)) = (index_of(rd.to_reg()), index_of(rn), index_of(rm), index_of(ra)) {
                ctx.subtracted_product(out, quotient, divisor, dividend);
            }
            Ok(())
        }
        Inst::AluRRImmShift {
            alu_op: alu_op @ (ALUOp::Lsr | ALUOp::Asr),
            size: OperandSize::Size64,
            rd,
            rn,
            immshift,
        } => {
            check_output(ctx, vcode, rd, &[], |_vcode| clamp_range(ctx, 64, 64, None))?;
            if let (Some(out), Some(input)) = (index_of(rd.to_reg()), index_of(rn)) {
                let shift = match alu_op {
                    ALUOp::Lsr => Shift::Logical,
                    _ => Shift::Arithmetic,
                };
                ctx.shifted_right(out, input, immshift.value(), shift);
                if alu_op == ALUOp::Asr && immshift.value() == 63 {
                    ctx.sign(out, input);
                }
            }
            Ok(())
        }
        Inst::AluRRR { rd, size, .. }
        | Inst::AluRRImm12 { rd, size, .. }
        | Inst::AluRRRShift { rd, size, .. }
        | Inst::AluRRRExtend { rd, size, .. }
        | Inst::AluRRImmLogic { rd, size, .. }
        | Inst::AluRRImmShift { rd, size, .. } => check_output(ctx, vcode, rd, &[], |_vcode| {
            clamp_range(ctx, 64, size.bits().into(), None)
        }),

        Inst::Extend {
            rd,
            from_bits,
            to_bits,
            ..
        } => check_output(ctx, vcode, rd, &[], |_vcode| {
            clamp_range(ctx, to_bits.into(), from_bits.into(), None)
        }),

        Inst::MovWide {
            op: MoveWideOp::MovZ,
            imm,
            size: _,
            rd,
        } => {
            let constant = u64::from(imm.bits) << (imm.shift * 16);
            check_constant(ctx, vcode, rd, 64, constant)
        }

        Inst::MovWide {
            op: MoveWideOp::MovN,
            imm,
            size,
            rd,
        } => {
            let constant = !(u64::from(imm.bits) << (imm.shift * 16)) & size.max_value();
            check_constant(ctx, vcode, rd, 64, constant)
        }

        Inst::MovK { rd, rn, imm, .. } => {
            let input = get_fact_or_default(vcode, rn, 64);
            if let Some(input_constant) = input.as_const(64) {
                let mask = 0xffff << (imm.shift * 16);
                let constant = u64::from(imm.bits) << (imm.shift * 16);
                let constant = (input_constant & !mask) | constant;
                check_constant(ctx, vcode, rd, 64, constant)
            } else {
                check_output(ctx, vcode, rd, &[], |_vcode| {
                    Ok(Some(Fact::max_range_for_width(64)))
                })
            }
        }

        Inst::Call { .. } | Inst::CallInd { .. } | Inst::ReturnCall { .. } | Inst::ReturnCallInd { .. } | Inst::Rets { .. } => Ok(()),

        Inst::LoadExtNameGot { .. } | Inst::LoadExtNameNear { .. } | Inst::LoadExtNameFar { .. } => Ok(()),

        Inst::LoadAddr {
            mem: AMode::SlotOffset { .. },
            ..
        } => Ok(()),

        _ if vcode.inst_defines_facts(inst_idx) => Err(PccError::UnsupportedFact),

        _ => Ok(()),
    }
}

fn check_load(
    ctx: &FactContext,
    rd: Option<Reg>,
    flags: MemFlagsData,
    addr: &AMode,
    vcode: &mut VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let result_fact = rd.and_then(|rd| vcode.vreg_fact(rd.into())).cloned();
    let bits = u16::try_from(ty.bits()).unwrap();
    let loaded = check_addr(
        ctx,
        flags,
        addr,
        vcode,
        ty,
        LoadOrStore::Load {
            result_fact: result_fact.as_ref(),
            from_bits: bits,
            to_bits: bits,
            loaded_into: rd.and_then(index_of),
        },
    )?;
    if let (Some(rd), Some(fact), None) = (rd, loaded, result_fact)
        && fact.propagates()
    {
        vcode.set_vreg_fact(rd.into(), fact);
    }
    Ok(())
}

fn check_store(
    ctx: &FactContext,
    rd: Option<Reg>,
    flags: MemFlagsData,
    addr: &AMode,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let stored_fact = rd.and_then(|rd| vcode.vreg_fact(rd.into()));
    let stored = rd.and_then(index_of).map(Operand::Reg);
    check_addr(
        ctx,
        flags,
        addr,
        vcode,
        ty,
        LoadOrStore::Store { stored_fact, stored },
    )
    .map(|_| ())
}

fn check_addr<'a>(
    ctx: &FactContext,
    flags: MemFlagsData,
    addr: &AMode,
    vcode: &VCode<Inst>,
    ty: Type,
    op: LoadOrStore<'a>,
) -> PccResult<Option<Fact>> {
    let address = address_fact(ctx, vcode, addr, ty);
    if !flags.checked() {
        return match op {
            LoadOrStore::Load { result_fact, .. } => unchecked(result_fact).map(|()| None),
            LoadOrStore::Store { stored, .. } => {
                if let Ok(Some(address)) = &address {
                    ctx.note_store(address, ty, stored)?;
                }
                Ok(None)
            }
        };
    }

    trace!("check_addr: {:?}", addr);

    let check = |addr: &Fact, ty: Type| -> PccResult<Option<Fact>> {
        match op {
            LoadOrStore::Load {
                result_fact,
                from_bits,
                to_bits,
                loaded_into,
            } => {
                ctx.note_load(addr, ty, loaded_into, 0);
                let loaded_fact =
                    clamp_range(ctx, to_bits, from_bits, ctx.load(addr, ty)?)?;
                trace!(
                    "checking a load: loaded_fact = {loaded_fact:?} result_fact = {result_fact:?}"
                );
                if ctx.subsumes_fact_optionals(loaded_fact.as_ref(), result_fact) {
                    Ok(loaded_fact)
                } else {
                    Err(PccError::UnsupportedFact)
                }
            }
            LoadOrStore::Store { stored_fact, stored } => {
                ctx.store(addr, ty, stored_fact)?;
                ctx.note_store(addr, ty, stored)?;
                Ok(None)
            }
        }
    };

    match address? {
        Some(address) => check(&address, ty),
        None => Ok(None),
    }
}

fn address_fact(ctx: &FactContext, vcode: &VCode<Inst>, addr: &AMode, ty: Type) -> PccResult<Option<Fact>> {
    match addr {
        &AMode::RegReg { rn, rm } => {
            let sum = fail_if_missing(pointer_plus(ctx, vcode, rn, rm, 1).or_else(|| pointer_plus(ctx, vcode, rm, rn, 1)))?;
            trace!("sum = {sum:?}");
            Ok(Some(sum))
        }
        &AMode::RegScaled { rn, rm } => Ok(Some(fail_if_missing(pointer_plus(ctx, vcode, rn, rm, ty.bytes()))?)),
        &AMode::RegScaledExtended { rn, rm, extendop } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let rm = get_fact_or_default(vcode, rm, 64);
            let rm_extended = fail_if_missing(extend_fact(ctx, &rm, extendop))?;
            let rm_scaled = fail_if_missing(ctx.scale(&rm_extended, 64, ty.bytes()))?;
            Ok(Some(fail_if_missing(ctx.add(&rn, &rm_scaled, 64))?))
        }
        &AMode::RegExtended { rn, rm, extendop } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let rm = get_fact_or_default(vcode, rm, 64);
            let rm_extended = fail_if_missing(extend_fact(ctx, &rm, extendop))?;
            Ok(Some(fail_if_missing(ctx.add(&rn, &rm_extended, 64))?))
        }
        &AMode::Unscaled { rn, simm9 } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            Ok(Some(fail_if_missing(ctx.offset(&rn, 64, simm9.value.into()))?))
        }
        &AMode::UnsignedOffset { rn, uimm12 } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            // N.B.: the architecture scales the immediate in the
            // encoded instruction by the size of the loaded type, so
            // e.g. an offset field of 4095 can mean a load of offset
            // 32760 (= 4095 * 8) for I64s. The `UImm12Scaled` type
            // stores the *scaled* value, so we don't need to multiply
            // (again) by the type's size here.
            let offset: u64 = uimm12.value().into();
            // This `unwrap()` will always succeed because the value
            // will always be positive and much smaller than
            // `i64::MAX` (see above).
            Ok(Some(fail_if_missing(ctx.offset(&rn, 64, i64::try_from(offset).unwrap()))?))
        }
        &AMode::Label { .. } | &AMode::Const { .. } => Ok(None),
        &AMode::RegOffset { rn, off, .. } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            Ok(Some(fail_if_missing(ctx.offset(&rn, 64, off))?))
        }
        &AMode::SlotOffset { off } => Ok(Some(fail_if_missing(ctx.slot_at(vcode.abi.sized_stackslot_offsets(), off))?)),
        &AMode::SPOffset { .. }
        | &AMode::FPOffset { .. }
        | &AMode::IncomingArg { .. }
        | &AMode::SPPostIndexed { .. }
        | &AMode::SPPreIndexed { .. } => Ok(None),
    }
}

fn unchecked(result_fact: Option<&Fact>) -> PccResult<()> {
    match result_fact {
        Some(_) => Err(PccError::UnsupportedFact),
        None => Ok(()),
    }
}

fn refuse_checked(flags: MemFlagsData) -> PccResult<()> {
    if flags.checked() {
        Err(PccError::UnimplementedInst)
    } else {
        Ok(())
    }
}

fn check_load_addr(
    ctx: &FactContext,
    rd: Option<Reg>,
    flags: MemFlagsData,
    reg: Reg,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let result_fact = rd.and_then(|rd| vcode.vreg_fact(rd.into()));
    if !flags.checked() {
        return unchecked(result_fact);
    }
    let fact = get_fact_or_default(vcode, reg, 64);
    let bits = u16::try_from(ty.bits()).unwrap();
    let loaded = clamp_range(ctx, bits, bits, ctx.load(&fact, ty)?)?;
    check_subsumes_optionals(ctx, loaded.as_ref(), result_fact)
}

fn check_store_addr(
    ctx: &FactContext,
    flags: MemFlagsData,
    reg: Reg,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let fact = get_fact_or_default(vcode, reg, 64);
    if flags.checked() {
        ctx.store(&fact, ty, None)?;
    }
    ctx.note_store(&fact, ty, None)
}

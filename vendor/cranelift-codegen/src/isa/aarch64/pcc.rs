//! Proof-carrying code checking for AArch64 VCode.

use crate::ir::MemFlagsData;
use crate::ir::pcc::*;
use crate::ir::types::*;
use crate::isa::aarch64::inst::Inst;
use crate::isa::aarch64::inst::args::{Cond, ShiftOp};
use crate::isa::aarch64::inst::regs::zero_reg;
use crate::ir::condcodes::IntCC;
use crate::isa::aarch64::inst::args::CondBrKind;
use crate::isa::aarch64::inst::{ALUOp, MoveWideOp, OperandSize};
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
    test: Option<u32>,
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

fn equate(ctx: &FactContext, rd: Reg, rn: Option<Reg>, k: i64) {
    let Some(out) = index_of(rd) else {
        return;
    };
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
    let inst = &vcode[inst_idx];
    trace!("Checking facts on inst: {:?}", inst);

    // We only persist flag state for one instruction, because we
    // can't exhaustively enumerate all flags-effecting ops; so take
    // the `cmp_state` here and perhaps use it below but don't let it
    // remain.
    let compare = state.compare.take();
    let test = state.test.take();
    trace!(" * with compare = {compare:?}, test = {test:?}");

    match *inst {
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
            alu_op: ALUOp::Add | ALUOp::AddS,
            size: OperandSize::Size64,
            rd,
            rn,
            rm,
        } if rd.to_reg() != zero_reg() => check_output(ctx, vcode, rd, &[rn, rm], |vcode| {
            let summed = pointer_plus(ctx, vcode, rn, rm, 1).or_else(|| pointer_plus(ctx, vcode, rm, rn, 1));
            clamp_range(ctx, 64, 64, summed)
        }),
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
            alu_op: ALUOp::Add | ALUOp::AddS,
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
                equate(ctx, rd.to_reg(), Some(rn), imm12);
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
                equate(ctx, rd.to_reg(), Some(rn), -imm12);
            }
            Ok(())
        }
        Inst::AluRRR {
            alu_op: ALUOp::Sub,
            size,
            rd,
            rn,
            rm,
        } => check_binop(ctx, vcode, 64, rd, rn, rm, |rn, rm| {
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
        }),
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

        Inst::CSet { rd, cond } => {
            note_compare_set(ctx, rd.to_reg(), cond, compare);
            check_output(ctx, vcode, rd, &[], |_vcode| Ok(Some(Fact::Range { bit_width: 64, min: 0, max: 1 })))
        }

        Inst::CondBr {
            taken,
            not_taken,
            kind,
        } => {
            let condition = match kind {
                CondBrKind::Cond(cond) => match (condition_code(cond), compare, test) {
                    (Some(cc), Some((lhs, rhs)), _) => Some(Condition::Compare { cc, lhs, rhs }),
                    (Some(IntCC::NotEqual), None, Some(reg)) => Some(Condition::Holds(reg)),
                    (Some(IntCC::Equal), None, Some(reg)) => Some(Condition::Fails(reg)),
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
            equate(ctx, rd.to_reg(), Some(rm), 0);
            Ok(())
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

        _ if vcode.inst_defines_facts(inst_idx) => Err(PccError::UnsupportedFact),

        _ => Ok(()),
    }
}

fn check_load(
    ctx: &FactContext,
    rd: Option<Reg>,
    flags: MemFlagsData,
    addr: &AMode,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let result_fact = rd.and_then(|rd| vcode.vreg_fact(rd.into()));
    let bits = u16::try_from(ty.bits()).unwrap();
    check_addr(
        ctx,
        flags,
        addr,
        vcode,
        ty,
        LoadOrStore::Load {
            result_fact,
            from_bits: bits,
            to_bits: bits,
            loaded_into: rd.and_then(index_of),
        },
    )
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
    check_addr(
        ctx,
        flags,
        addr,
        vcode,
        ty,
        LoadOrStore::Store { stored_fact },
    )
}

fn check_addr<'a>(
    ctx: &FactContext,
    flags: MemFlagsData,
    addr: &AMode,
    vcode: &VCode<Inst>,
    ty: Type,
    op: LoadOrStore<'a>,
) -> PccResult<()> {
    if !flags.checked() {
        return match op {
            LoadOrStore::Load { result_fact, .. } => unchecked(result_fact),
            LoadOrStore::Store { .. } => Ok(()),
        };
    }

    trace!("check_addr: {:?}", addr);

    let check = |addr: &Fact, ty: Type| -> PccResult<()> {
        match op {
            LoadOrStore::Load {
                result_fact,
                from_bits,
                to_bits,
                loaded_into,
            } => {
                ctx.note_load(addr, ty, loaded_into);
                let loaded_fact =
                    clamp_range(ctx, to_bits, from_bits, ctx.load(addr, ty)?.cloned())?;
                trace!(
                    "checking a load: loaded_fact = {loaded_fact:?} result_fact = {result_fact:?}"
                );
                if ctx.subsumes_fact_optionals(loaded_fact.as_ref(), result_fact) {
                    Ok(())
                } else {
                    Err(PccError::UnsupportedFact)
                }
            }
            LoadOrStore::Store { stored_fact } => ctx.store(addr, ty, stored_fact),
        }
    };

    match addr {
        &AMode::RegReg { rn, rm } => {
            let sum = fail_if_missing(pointer_plus(ctx, vcode, rn, rm, 1).or_else(|| pointer_plus(ctx, vcode, rm, rn, 1)))?;
            trace!("sum = {sum:?}");
            check(&sum, ty)
        }
        &AMode::RegScaled { rn, rm } => {
            let sum = fail_if_missing(pointer_plus(ctx, vcode, rn, rm, ty.bytes()))?;
            check(&sum, ty)
        }
        &AMode::RegScaledExtended { rn, rm, extendop } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let rm = get_fact_or_default(vcode, rm, 64);
            let rm_extended = fail_if_missing(extend_fact(ctx, &rm, extendop))?;
            let rm_scaled = fail_if_missing(ctx.scale(&rm_extended, 64, ty.bytes()))?;
            let sum = fail_if_missing(ctx.add(&rn, &rm_scaled, 64))?;
            check(&sum, ty)
        }
        &AMode::RegExtended { rn, rm, extendop } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let rm = get_fact_or_default(vcode, rm, 64);
            let rm_extended = fail_if_missing(extend_fact(ctx, &rm, extendop))?;
            let sum = fail_if_missing(ctx.add(&rn, &rm_extended, 64))?;
            check(&sum, ty)?;
            Ok(())
        }
        &AMode::Unscaled { rn, simm9 } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let sum = fail_if_missing(ctx.offset(&rn, 64, simm9.value.into()))?;
            check(&sum, ty)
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
            let sum = fail_if_missing(ctx.offset(&rn, 64, i64::try_from(offset).unwrap()))?;
            check(&sum, ty)
        }
        &AMode::Label { .. } | &AMode::Const { .. } => {
            // Always accept: labels and constants must be within the
            // generated code (else they won't be resolved).
            Ok(())
        }
        &AMode::RegOffset { rn, off, .. } => {
            let rn = get_fact_or_default(vcode, rn, 64);
            let sum = fail_if_missing(ctx.offset(&rn, 64, off))?;
            check(&sum, ty)
        }
        &AMode::SPOffset { .. }
        | &AMode::FPOffset { .. }
        | &AMode::IncomingArg { .. }
        | &AMode::SlotOffset { .. }
        | &AMode::SPPostIndexed { .. }
        | &AMode::SPPreIndexed { .. } => {
            // We trust ABI code (for now!) and no lowering rules
            // lower input value accesses directly to these.
            Ok(())
        }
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
    let loaded = clamp_range(ctx, bits, bits, ctx.load(&fact, ty)?.cloned())?;
    check_subsumes_optionals(ctx, loaded.as_ref(), result_fact)
}

fn check_store_addr(
    ctx: &FactContext,
    flags: MemFlagsData,
    reg: Reg,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    if !flags.checked() {
        return Ok(());
    }
    let fact = get_fact_or_default(vcode, reg, 64);
    let _output_fact = ctx.store(&fact, ty, None)?;
    Ok(())
}

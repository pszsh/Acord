//! Proof-carrying-code validation for x64 VCode.

use crate::ir::condcodes::IntCC;
use crate::ir::pcc::*;
use crate::ir::types::*;
use crate::isa::x64::inst::Inst;
use crate::isa::x64::inst::args::{Amode, CC, Gpr, RegMem, SyntheticAmode, ToWritableReg, WritableGpr};
use crate::isa::x64::inst::external::{AsmInst, PairedGpr};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use cranelift_assembler_x64 as asm;
use crate::machinst::pcc::*;
use crate::machinst::{InsnIndex, VCode};
use crate::machinst::{Reg, Writable};
use crate::trace;

fn undefined_result(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: Writable<Gpr>,
    reg_bits: u16,
    result_bits: u16,
) -> PccResult<()> {
    check_output(ctx, vcode, dst.to_writable_reg(), &[], |_vcode| {
        clamp_range(ctx, reg_bits, result_bits, None)
    })
}

/// Flow-state between facts.
#[derive(Clone, Debug, Default)]
pub(crate) struct FactFlowState {
    compare: Option<(Operand, Operand)>,
    tested: Option<u32>,
    copied: BTreeMap<u32, u32>,
    inverted: BTreeMap<u32, u32>,
}

fn original(state: &FactFlowState, reg: u32) -> u32 {
    state.copied.get(&reg).copied().unwrap_or(reg)
}

fn note_set(ctx: &FactContext, vcode: &VCode<Inst>, inst_idx: InsnIndex, dst: &asm::GprMem<WritableGpr, Gpr>, cc: CC, compare: Option<(Operand, Operand)>) -> PccResult<()> {
    defines_no_facts(vcode, inst_idx)?;
    if let (asm::GprMem::Gpr(dst), Some(cc), Some((lhs, rhs))) = (dst, condition_code(cc), compare)
        && let Some(out) = index_of(dst.to_reg().to_reg())
    {
        ctx.compared(out, vec![Condition::Compare { cc, lhs, rhs }]);
    }
    Ok(())
}

fn note_test(ctx: &FactContext, inst_idx: InsnIndex, state: &mut FactFlowState, left: &asm::GprMem<Gpr, Gpr>, right: Reg) {
    let asm::GprMem::Gpr(left) = left else { return };
    let (Some(a), Some(b)) = (index_of(left.to_reg()), index_of(right)) else { return };
    if a == b {
        state.compare = Some((Operand::Reg(a), Operand::Imm(0)));
        return;
    }
    if let (Some(mut both), Some(other)) = (ctx.conditions(a), ctx.conditions(b)) {
        both.extend(other);
        let key = u32::MAX - inst_idx.index() as u32;
        ctx.compared(key, both);
        state.tested = Some(key);
    }
}

fn condition_code(cc: CC) -> Option<IntCC> {
    Some(match cc {
        CC::Z => IntCC::Equal,
        CC::NZ => IntCC::NotEqual,
        CC::B => IntCC::UnsignedLessThan,
        CC::NB => IntCC::UnsignedGreaterThanOrEqual,
        CC::BE => IntCC::UnsignedLessThanOrEqual,
        CC::NBE => IntCC::UnsignedGreaterThan,
        CC::L => IntCC::SignedLessThan,
        CC::NL => IntCC::SignedGreaterThanOrEqual,
        CC::LE => IntCC::SignedLessThanOrEqual,
        CC::NLE => IntCC::SignedGreaterThan,
        _ => return None,
    })
}

fn register(operand: &asm::GprMem<Gpr, Gpr>) -> Option<Operand> {
    match operand {
        asm::GprMem::Gpr(reg) => index_of(reg.to_reg()).map(Operand::Reg),
        asm::GprMem::Mem(_) => None,
    }
}

fn equate(ctx: &FactContext, out: Reg, input: Reg, k: i64) {
    if let (Some(out), Some(input)) = (index_of(out), index_of(input)) {
        ctx.equate(out, Some(input), k);
    }
}

fn indexed(ctx: &FactContext, vcode: &VCode<Inst>, base: Reg, index: Reg, shift: u8, bits: u16) -> Option<Fact> {
    let base = get_fact_or_default(vcode, base, bits);
    if let Some(fact) = index_of(index).and_then(|reg| ctx.index(&base, reg, 1u32 << shift)) {
        return Some(fact);
    }
    let index = get_fact_or_default(vcode, index, bits);
    let shifted = ctx.shl(&index, bits, shift.into())?;
    ctx.add(&base, &shifted, bits)
}

pub(crate) fn check(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    inst_idx: InsnIndex,
    state: &mut FactFlowState,
) -> PccResult<()> {
    trace!("Checking facts on inst: {:?}", vcode[inst_idx]);

    // We only persist flag state for one instruction, because we
    // can't exhaustively enumerate all flags-effecting ops; so take
    // the `cmp_state` here and perhaps use it below but don't let it
    // remain.
    let compare = state.compare.take();
    let tested = state.tested.take();

    match vcode[inst_idx] {
        Inst::Args { .. } => {
            // Defs on the args have "axiomatic facts": we trust the
            // ABI code to pass through the values unharmed, so the
            // facts given to us in the CLIF should still be true.
            Ok(())
        }

        Inst::CheckedSRemSeq {
            dst_quotient,
            dst_remainder,
            ..
        } => {
            undefined_result(ctx, vcode, dst_quotient, 64, 64)?;
            undefined_result(ctx, vcode, dst_remainder, 64, 64)?;
            Ok(())
        }

        Inst::CheckedSRemSeq8 { dst, .. } => undefined_result(ctx, vcode, dst, 64, 64),

        Inst::MovFromPReg { dst, .. } => undefined_result(ctx, vcode, dst, 64, 64),
        Inst::MovToPReg { .. } => Ok(()),

        Inst::XmmCmove { dst, .. } => ensure_no_fact(vcode, dst.to_writable_reg().to_reg()),

        Inst::StackProbeLoop { tmp, .. } => ensure_no_fact(vcode, tmp.to_reg()),

        Inst::CvtUint64ToFloatSeq {
            dst,
            tmp_gpr1,
            tmp_gpr2,
            ..
        } => {
            ensure_no_fact(vcode, dst.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp_gpr1.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp_gpr2.to_writable_reg().to_reg())?;
            Ok(())
        }

        Inst::CvtFloatToSintSeq {
            dst,
            tmp_gpr,
            tmp_xmm,
            ..
        } => {
            undefined_result(ctx, vcode, dst, 64, 64)?;
            ensure_no_fact(vcode, tmp_gpr.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp_xmm.to_writable_reg().to_reg())?;
            Ok(())
        }

        Inst::CvtFloatToUintSeq {
            dst,
            tmp_gpr,
            tmp_xmm,
            tmp_xmm2,
            ..
        } => {
            undefined_result(ctx, vcode, dst, 64, 64)?;
            ensure_no_fact(vcode, tmp_gpr.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp_xmm.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp_xmm2.to_writable_reg().to_reg())?;
            Ok(())
        }

        Inst::XmmMinMaxSeq { dst, .. } => ensure_no_fact(vcode, dst.to_writable_reg().to_reg()),

        Inst::JmpCond {
            cc,
            taken,
            not_taken,
        } => {
            match (tested, cc) {
                (Some(key), CC::NZ) => ctx.branch_on(taken.block(), not_taken.block(), Condition::Holds(key)),
                (Some(key), CC::Z) => ctx.branch_on(taken.block(), not_taken.block(), Condition::Fails(key)),
                _ => {
                    if let (Some(cc), Some((lhs, rhs))) = (condition_code(cc), compare) {
                        ctx.branch_on(taken.block(), not_taken.block(), Condition::Compare { cc, lhs, rhs });
                    }
                }
            }
            Ok(())
        }

        Inst::JmpKnown { .. }
        | Inst::WinchJmpIf { .. }
        | Inst::JmpCondOr { .. }
        | Inst::TrapIf { .. }
        | Inst::TrapIfAnd { .. }
        | Inst::TrapIfOr { .. } => Ok(()),
        Inst::Rets { .. } => Ok(()),

        Inst::CallKnown { .. } | Inst::ReturnCallKnown { .. } | Inst::ReturnCallUnknown { .. } => Ok(()),

        Inst::CallUnknown { ref info } => {
            if let RegMem::Mem { addr } = &info.dest {
                check_load(ctx, None, addr, vcode, I64, 64)?;
            }
            Ok(())
        }

        Inst::JmpTableSeq { tmp1, tmp2, .. } => {
            ensure_no_fact(vcode, tmp1.to_reg())?;
            ensure_no_fact(vcode, tmp2.to_reg())?;
            Ok(())
        }

        Inst::LoadExtName { .. } => Ok(()),

        Inst::AtomicRmwSeq {
            ref mem,
            temp,
            dst_old,
            ..
        } => {
            ensure_no_fact(vcode, *dst_old.to_reg())?;
            ensure_no_fact(vcode, *temp.to_reg())?;
            check_store(ctx, None, mem, vcode, I64)?;
            Ok(())
        }

        Inst::Atomic128RmwSeq { ref args } => {
            ensure_no_fact(vcode, *args.dst_old_low.to_reg())?;
            ensure_no_fact(vcode, *args.dst_old_high.to_reg())?;
            ensure_no_fact(vcode, *args.temp_low.to_reg())?;
            ensure_no_fact(vcode, *args.temp_high.to_reg())?;
            check_store(ctx, None, &args.mem_low, vcode, I128)?;
            Ok(())
        }

        Inst::Atomic128XchgSeq { ref args } => {
            ensure_no_fact(vcode, *args.dst_old_low.to_reg())?;
            ensure_no_fact(vcode, *args.dst_old_high.to_reg())?;
            check_store(ctx, None, &args.mem_low, vcode, I128)?;
            Ok(())
        }

        Inst::XmmUninitializedValue { dst } => {
            ensure_no_fact(vcode, dst.to_writable_reg().to_reg())
        }

        Inst::GprUninitializedValue { dst } => {
            ensure_no_fact(vcode, dst.to_writable_reg().to_reg())
        }

        Inst::ElfTlsGetAddr { dst, .. } | Inst::MachOTlsGetAddr { dst, .. } => {
            ensure_no_fact(vcode, dst.to_writable_reg().to_reg())
        }
        Inst::CoffTlsGetAddr { dst, tmp, .. } => {
            ensure_no_fact(vcode, dst.to_writable_reg().to_reg())?;
            ensure_no_fact(vcode, tmp.to_writable_reg().to_reg())?;
            Ok(())
        }

        Inst::Unwind { .. } | Inst::DummyUse { .. } => Ok(()),

        Inst::StackSwitchBasic { .. } => Err(PccError::UnimplementedInst),

        Inst::LabelAddress { .. } => Err(PccError::UnimplementedInst),

        Inst::SequencePoint { .. } => Ok(()),

        Inst::External { ref inst } => {
            let inst = inst.clone();
            check_external(ctx, vcode, inst_idx, &inst, state, compare)
        }
    }
}

fn check_external(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    inst_idx: InsnIndex,
    inst: &AsmInst,
    state: &mut FactFlowState,
    compare: Option<(Operand, Operand)>,
) -> PccResult<()> {
    let loaded = check_access(ctx, vcode, inst)?;
    match inst {
        AsmInst::movq_rm(i) => {
            let dst = i.r64.as_ref().to_writable_reg();
            fill(ctx, vcode, dst, &i.rm64, 64, loaded)?;
            if let asm::GprMem::Gpr(src) = &i.rm64 {
                equate(ctx, dst.to_reg(), src.to_reg(), 0);
                if let (Some(out), Some(input)) = (index_of(dst.to_reg()), index_of(src.to_reg())) {
                    let root = original(state, input);
                    state.copied.insert(out, root);
                }
            }
            Ok(())
        }
        AsmInst::setl_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::L, compare),
        AsmInst::setle_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::LE, compare),
        AsmInst::setg_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::NLE, compare),
        AsmInst::setge_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::NL, compare),
        AsmInst::sete_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::Z, compare),
        AsmInst::setne_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::NZ, compare),
        AsmInst::setb_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::B, compare),
        AsmInst::setbe_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::BE, compare),
        AsmInst::seta_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::NBE, compare),
        AsmInst::setae_m(i) => note_set(ctx, vcode, inst_idx, &i.rm8, CC::NB, compare),
        AsmInst::notq_m(i) => {
            defines_no_facts(vcode, inst_idx)?;
            if let asm::GprMem::Gpr(paired) = &i.rm64
                && let (Some(out), Some(input)) = (index_of(paired.write.to_writable_reg().to_reg()), index_of(paired.read.to_reg()))
            {
                let root = original(state, input);
                state.inverted.insert(out, root);
            }
            Ok(())
        }
        AsmInst::shrq_mi(i) if i.imm8.value() == 63 => {
            defines_no_facts(vcode, inst_idx)?;
            if let asm::GprMem::Gpr(paired) = &i.rm64
                && let (Some(out), Some(input)) = (index_of(paired.write.to_writable_reg().to_reg()), index_of(paired.read.to_reg()))
            {
                let condition = match state.inverted.get(&input) {
                    Some(&x) => Condition::Compare { cc: IntCC::SignedGreaterThanOrEqual, lhs: Operand::Reg(x), rhs: Operand::Imm(0) },
                    None => Condition::Compare { cc: IntCC::SignedLessThan, lhs: Operand::Reg(original(state, input)), rhs: Operand::Imm(0) },
                };
                ctx.compared(out, vec![condition]);
            }
            Ok(())
        }
        AsmInst::testb_mr(i) => {
            note_test(ctx, inst_idx, state, &i.rm8, i.r8.as_ref().to_reg());
            Ok(())
        }
        AsmInst::movl_rm(i) => fill(ctx, vcode, i.r32.as_ref().to_writable_reg(), &i.rm32, 32, loaded),
        AsmInst::movzbq_rm(i) => fill(ctx, vcode, i.r64.as_ref().to_writable_reg(), &i.rm8, 8, loaded),
        AsmInst::movzbl_rm(i) => fill(ctx, vcode, i.r32.as_ref().to_writable_reg(), &i.rm8, 8, loaded),
        AsmInst::movzwq_rm(i) => fill(ctx, vcode, i.r64.as_ref().to_writable_reg(), &i.rm16, 16, loaded),
        AsmInst::movzwl_rm(i) => fill(ctx, vcode, i.r32.as_ref().to_writable_reg(), &i.rm16, 16, loaded),

        AsmInst::movq_mr(i) => copy_into(ctx, vcode, &i.rm64, i.r64.as_ref().to_reg(), 64),
        AsmInst::movl_mr(i) => copy_into(ctx, vcode, &i.rm32, i.r32.as_ref().to_reg(), 32),

        AsmInst::movl_oi(i) => {
            let dst = i.r32.as_ref().to_writable_reg();
            check_constant(ctx, vcode, dst, 64, u64::from(i.imm32.value()))
        }
        AsmInst::movabsq_oi(i) => {
            let dst = i.r64.as_ref().to_writable_reg();
            check_constant(ctx, vcode, dst, 64, i.imm64.value())
        }
        AsmInst::movq_mi_sxl(i) => match &i.rm64 {
            asm::GprMem::Gpr(dst) => {
                let value = i64::from(i.imm32.value()).cast_unsigned();
                check_constant(ctx, vcode, dst.to_writable_reg(), 64, value)
            }
            asm::GprMem::Mem(_) => Ok(()),
        },

        AsmInst::addq_rm(i) => add_into(ctx, vcode, i.r64.as_ref(), &i.rm64, 64, loaded),
        AsmInst::addl_rm(i) => add_into(ctx, vcode, i.r32.as_ref(), &i.rm32, 32, loaded),
        AsmInst::addq_mr(i) => add_onto(ctx, vcode, &i.rm64, i.r64.as_ref().to_reg(), 64),
        AsmInst::addl_mr(i) => add_onto(ctx, vcode, &i.rm32, i.r32.as_ref().to_reg(), 32),
        AsmInst::addq_mi_sxb(i) => offset_by(ctx, vcode, &i.rm64, i64::from(i.imm8.value()), 64),
        AsmInst::addq_mi_sxl(i) => offset_by(ctx, vcode, &i.rm64, i64::from(i.imm32.value()), 64),
        AsmInst::subq_mi_sxb(i) => offset_by(ctx, vcode, &i.rm64, -i64::from(i.imm8.value()), 64),
        AsmInst::subq_mi_sxl(i) => offset_by(ctx, vcode, &i.rm64, -i64::from(i.imm32.value()), 64),
        AsmInst::addl_mi_sxb(i) => offset_by(ctx, vcode, &i.rm32, i64::from(i.imm8.value()), 32),
        AsmInst::addl_mi(i) => offset_by(ctx, vcode, &i.rm32, i64::from(i.imm32.value()), 32),
        AsmInst::subl_mi_sxb(i) => offset_by(ctx, vcode, &i.rm32, -i64::from(i.imm8.value()), 32),
        AsmInst::subl_mi(i) => offset_by(ctx, vcode, &i.rm32, -i64::from(i.imm32.value()), 32),

        AsmInst::shlq_mi(i) => shift_left(ctx, vcode, &i.rm64, i.imm8.value() & 63, 64),
        AsmInst::shll_mi(i) => shift_left(ctx, vcode, &i.rm32, i.imm8.value() & 31, 32),
        AsmInst::shlq_m1(i) => shift_left(ctx, vcode, &i.rm64, 1, 64),
        AsmInst::shll_m1(i) => shift_left(ctx, vcode, &i.rm32, 1, 32),

        AsmInst::xorq_rm(i) => zeroing(ctx, vcode, i.r64.as_ref(), &i.rm64),
        AsmInst::xorl_rm(i) => zeroing(ctx, vcode, i.r32.as_ref(), &i.rm32),

        AsmInst::leaq_rm(i) => {
            let dst = i.r64.as_ref().to_writable_reg();
            address_into(ctx, vcode, dst, &i.m64, 64)?;
            if let asm::Amode::ImmReg { base, simm32, .. } = &i.m64
                && simm32.offset.is_none()
            {
                equate(ctx, dst.to_reg(), base.to_reg(), simm32.simm32.value().into());
            }
            Ok(())
        }
        AsmInst::leal_rm(i) => address_into(ctx, vcode, i.r32.as_ref().to_writable_reg(), &i.m32, 32),

        AsmInst::cmpq_rm(i) => {
            state.compare = index_of(i.r64.as_ref().to_reg()).map(Operand::Reg).zip(register(&i.rm64));
            Ok(())
        }
        AsmInst::cmpq_mr(i) => {
            state.compare = register(&i.rm64).zip(index_of(i.r64.as_ref().to_reg()).map(Operand::Reg));
            Ok(())
        }
        AsmInst::cmpq_mi_sxb(i) => {
            state.compare = register(&i.rm64).map(|lhs| (lhs, Operand::Imm(i64::from(i.imm8.value()))));
            Ok(())
        }
        AsmInst::cmpq_mi(i) => {
            state.compare = register(&i.rm64).map(|lhs| (lhs, Operand::Imm(i64::from(i.imm32.value()))));
            Ok(())
        }
        AsmInst::testq_mr(i) => {
            note_test(ctx, inst_idx, state, &i.rm64, i.r64.as_ref().to_reg());
            Ok(())
        }

        _ => defines_no_facts(vcode, inst_idx),
    }
}

fn check_access(ctx: &FactContext, vcode: &VCode<Inst>, inst: &AsmInst) -> PccResult<Option<Fact>> {
    let Some(access) = inst.access() else {
        return Ok(None);
    };
    if !access.amode.checked() {
        if access.writes
            && let Some(ty) = access.bits.and_then(Type::int)
            && let Some(addr) = asm_address(ctx, vcode, access.amode, 64)
        {
            ctx.note_store(&addr, ty, stored_operand(inst))?;
        }
        return Ok(None);
    }
    let bits = access.bits.ok_or(PccError::UnimplementedInst)?;
    let ty = Type::int(bits).ok_or(PccError::UnimplementedInst)?;
    let addr = asm_address(ctx, vcode, access.amode, 64).ok_or(PccError::MissingFact)?;
    let loaded = if access.reads {
        ctx.load(&addr, ty)?
    } else {
        None
    };
    match inst {
        AsmInst::movq_rm(i) => ctx.note_load(&addr, ty, index_of(i.r64.as_ref().to_writable_reg().to_reg()), 0),
        AsmInst::addq_rm(i) => {
            let pair = i.r64.as_ref();
            if let Some(added) = vcode.vreg_fact(pair.read.to_reg().into()).and_then(|fact| fact.as_const(64)) {
                ctx.note_load(&addr, ty, index_of(pair.write.to_writable_reg().to_reg()), added as i64);
            }
        }
        _ => {}
    }
    if access.writes {
        ctx.store(&addr, ty, stored_fact(vcode, inst, bits).as_ref())?;
        ctx.note_store(&addr, ty, stored_operand(inst))?;
    }
    Ok(loaded)
}

fn stored_operand(inst: &AsmInst) -> Option<crate::ir::pcc::Operand> {
    match inst {
        AsmInst::movq_mr(i) => index_of(i.r64.as_ref().to_reg()).map(crate::ir::pcc::Operand::Reg),
        AsmInst::movq_mi_sxl(i) => Some(crate::ir::pcc::Operand::Imm(i64::from(i.imm32.value()))),
        _ => None,
    }
}

fn stored_fact(vcode: &VCode<Inst>, inst: &AsmInst, bits: u16) -> Option<Fact> {
    let from_reg = |reg: Reg| vcode.vreg_fact(reg.into()).cloned();
    match inst {
        AsmInst::movq_mr(i) => from_reg(i.r64.as_ref().to_reg()),
        AsmInst::movl_mr(i) => from_reg(i.r32.as_ref().to_reg()),
        AsmInst::movw_mr(i) => from_reg(i.r16.as_ref().to_reg()),
        AsmInst::movb_mr(i) => from_reg(i.r8.as_ref().to_reg()),
        AsmInst::movq_mi_sxl(i) => Some(Fact::constant(bits, i64::from(i.imm32.value()).cast_unsigned())),
        AsmInst::movl_mi(i) => Some(Fact::constant(bits, u64::from(i.imm32.value()))),
        AsmInst::movw_mi(i) => Some(Fact::constant(bits, u64::from(i.imm16.value()))),
        AsmInst::movb_mi(i) => Some(Fact::constant(bits, u64::from(i.imm8.value()))),
        _ => None,
    }
}

fn asm_address(ctx: &FactContext, vcode: &VCode<Inst>, amode: &asm::Amode<Gpr>, bits: u16) -> Option<Fact> {
    match amode {
        asm::Amode::ImmReg { base, simm32, .. } => {
            if simm32.offset.is_some() {
                return None;
            }
            let base = get_fact_or_default(vcode, base.to_reg(), bits);
            ctx.offset(&base, bits, simm32.simm32.value().into())
        }
        asm::Amode::ImmRegRegShift {
            base,
            index,
            scale,
            simm32,
            ..
        } => {
            let shift = match scale {
                asm::Scale::One => 0,
                asm::Scale::Two => 1,
                asm::Scale::Four => 2,
                asm::Scale::Eight => 3,
            };
            let sum = indexed(ctx, vcode, base.to_reg(), index.as_ref().to_reg(), shift, bits)?;
            ctx.offset(&sum, bits, simm32.value().into())
        }
        asm::Amode::RipRelative { .. } => None,
    }
}

fn amode_registers(amode: &asm::Amode<Gpr>) -> Vec<Reg> {
    match amode {
        asm::Amode::ImmReg { base, .. } => vec![base.to_reg()],
        asm::Amode::ImmRegRegShift { base, index, .. } => {
            vec![base.to_reg(), index.as_ref().to_reg()]
        }
        asm::Amode::RipRelative { .. } => Vec::new(),
    }
}

fn operand_fact(vcode: &VCode<Inst>, operand: &asm::GprMem<Gpr, Gpr>, loaded: Option<Fact>) -> Fact {
    match operand {
        asm::GprMem::Gpr(reg) => get_fact_or_default(vcode, reg.to_reg(), 64),
        asm::GprMem::Mem(_) => loaded.unwrap_or_else(|| Fact::max_range_for_width(64)),
    }
}

fn fill(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: Writable<Reg>,
    src: &asm::GprMem<Gpr, Gpr>,
    from_bits: u16,
    loaded: Option<Fact>,
) -> PccResult<()> {
    match src {
        asm::GprMem::Gpr(src) => check_unop(ctx, vcode, 64, dst, src.to_reg(), |src| {
            clamp_range(ctx, 64, from_bits, Some(src.clone()))
        }),
        asm::GprMem::Mem(_) => check_output(ctx, vcode, dst, &[], |_vcode| {
            clamp_range(ctx, 64, from_bits, loaded)
        }),
    }
}

fn copy_into(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: &asm::GprMem<WritableGpr, Gpr>,
    src: Reg,
    bits: u16,
) -> PccResult<()> {
    match dst {
        asm::GprMem::Gpr(dst) => check_unop(ctx, vcode, 64, dst.to_writable_reg(), src, |src| {
            clamp_range(ctx, 64, bits, Some(src.clone()))
        }),
        asm::GprMem::Mem(_) => Ok(()),
    }
}

fn add_into(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: &PairedGpr,
    src2: &asm::GprMem<Gpr, Gpr>,
    bits: u16,
    loaded: Option<Fact>,
) -> PccResult<()> {
    let out = dst.write.to_writable_reg();
    let src1 = dst.read.to_reg();
    match src2 {
        asm::GprMem::Gpr(src2) => check_binop(ctx, vcode, 64, out, src1, src2.to_reg(), |lhs, rhs| {
            clamp_range(ctx, 64, bits, ctx.add(lhs, rhs, bits))
        }),
        asm::GprMem::Mem(_) => check_unop(ctx, vcode, 64, out, src1, |lhs| {
            let sum = loaded.and_then(|rhs| ctx.add(lhs, &rhs, bits));
            clamp_range(ctx, 64, bits, sum)
        }),
    }
}

fn add_onto(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: &asm::GprMem<PairedGpr, Gpr>,
    src2: Reg,
    bits: u16,
) -> PccResult<()> {
    match dst {
        asm::GprMem::Gpr(dst) => {
            check_binop(ctx, vcode, 64, dst.write.to_writable_reg(), dst.read.to_reg(), src2, |lhs, rhs| {
                clamp_range(ctx, 64, bits, ctx.add(lhs, rhs, bits))
            })
        }
        asm::GprMem::Mem(_) => Ok(()),
    }
}

fn offset_by(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: &asm::GprMem<PairedGpr, Gpr>,
    by: i64,
    bits: u16,
) -> PccResult<()> {
    match dst {
        asm::GprMem::Gpr(dst) => {
            check_unop(ctx, vcode, 64, dst.write.to_writable_reg(), dst.read.to_reg(), |src| {
                clamp_range(ctx, 64, bits, ctx.offset(src, bits, by))
            })?;
            if bits == 64 {
                equate(ctx, dst.write.to_writable_reg().to_reg(), dst.read.to_reg(), by);
            }
            Ok(())
        }
        asm::GprMem::Mem(_) => Ok(()),
    }
}

fn shift_left(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: &asm::GprMem<PairedGpr, Gpr>,
    amount: u8,
    bits: u16,
) -> PccResult<()> {
    match dst {
        asm::GprMem::Gpr(dst) => {
            check_unop(ctx, vcode, 64, dst.write.to_writable_reg(), dst.read.to_reg(), |src| {
                clamp_range(ctx, 64, bits, ctx.shl(src, bits, amount.into()))
            })?;
            if bits == 64
                && amount < 32
                && let (Some(out), Some(input)) = (index_of(dst.write.to_writable_reg().to_reg()), index_of(dst.read.to_reg()))
            {
                ctx.scaled(out, input, 1 << amount);
            }
            Ok(())
        }
        asm::GprMem::Mem(_) => Ok(()),
    }
}

fn address_into(
    ctx: &FactContext,
    vcode: &mut VCode<Inst>,
    dst: Writable<Reg>,
    amode: &asm::Amode<Gpr>,
    bits: u16,
) -> PccResult<()> {
    let inputs = amode_registers(amode);
    check_output(ctx, vcode, dst, &inputs, |vcode| {
        clamp_range(ctx, 64, bits, asm_address(ctx, vcode, amode, bits))
    })
}

fn zeroing(ctx: &FactContext, vcode: &mut VCode<Inst>, dst: &PairedGpr, src: &asm::GprMem<Gpr, Gpr>) -> PccResult<()> {
    let out = dst.write.to_writable_reg();
    match src {
        asm::GprMem::Gpr(src) if *src == dst.read => check_constant(ctx, vcode, out, 64, 0),
        _ => ensure_no_fact(vcode, out.to_reg()),
    }
}

fn check_load(
    ctx: &FactContext,
    dst: Option<Writable<Reg>>,
    src: &SyntheticAmode,
    vcode: &VCode<Inst>,
    ty: Type,
    to_bits: u16,
) -> PccResult<Option<Fact>> {
    let result_fact = dst.and_then(|dst| vcode.vreg_fact(dst.to_reg().into()));
    let from_bits = u16::try_from(ty.bits()).unwrap();
    check_mem(
        ctx,
        src,
        vcode,
        ty,
        LoadOrStore::Load {
            result_fact,
            from_bits,
            to_bits,
            loaded_into: dst.and_then(|dst| index_of(dst.to_reg())),
        },
    )
}

fn check_store(
    ctx: &FactContext,
    data: Option<Reg>,
    dst: &SyntheticAmode,
    vcode: &VCode<Inst>,
    ty: Type,
) -> PccResult<()> {
    let stored_fact = data.and_then(|data| vcode.vreg_fact(data.into()));
    let stored = data.and_then(index_of).map(crate::ir::pcc::Operand::Reg);
    check_mem(ctx, dst, vcode, ty, LoadOrStore::Store { stored_fact, stored }).map(|_| ())
}

fn check_mem<'a>(
    ctx: &FactContext,
    amode: &SyntheticAmode,
    vcode: &VCode<Inst>,
    ty: Type,
    op: LoadOrStore<'a>,
) -> PccResult<Option<Fact>> {
    let SyntheticAmode::Real(amode) = amode else {
        return Ok(None);
    };
    if !amode.get_flags().checked() {
        if let (LoadOrStore::Store { stored, .. }, Some(address)) = (&op, compute_addr(ctx, vcode, amode, 64)) {
            ctx.note_store(&address, ty, *stored)?;
        }
        return Ok(None);
    }
    let addr = compute_addr(ctx, vcode, amode, 64).ok_or(PccError::MissingFact)?;

    match op {
        LoadOrStore::Load {
            result_fact,
            from_bits,
            to_bits,
            loaded_into,
        } => {
            ctx.note_load(&addr, ty, loaded_into, 0);
            let loaded_fact = clamp_range(ctx, to_bits, from_bits, ctx.load(&addr, ty)?)?;
            trace!(
                "loaded_fact = {:?} result_fact = {:?}",
                loaded_fact, result_fact
            );
            if ctx.subsumes_fact_optionals(loaded_fact.as_ref(), result_fact) {
                Ok(loaded_fact.clone())
            } else {
                Err(PccError::UnsupportedFact)
            }
        }
        LoadOrStore::Store { stored_fact, stored } => {
            ctx.store(&addr, ty, stored_fact)?;
            ctx.note_store(&addr, ty, stored)?;
            Ok(None)
        }
    }
}

fn compute_addr(ctx: &FactContext, vcode: &VCode<Inst>, amode: &Amode, bits: u16) -> Option<Fact> {
    trace!("compute_addr: {:?}", amode);
    match *amode {
        Amode::ImmReg { simm32, base, .. } => {
            let base = get_fact_or_default(vcode, base, bits);
            trace!("base = {:?}", base);
            let simm32: i64 = simm32.into();
            let simm32: u64 = simm32 as u64;
            let offset = Fact::constant(bits, simm32);
            let sum = ctx.add(&base, &offset, bits)?;
            trace!("sum = {:?}", sum);
            Some(sum)
        }
        Amode::ImmRegRegShift {
            simm32,
            base,
            index,
            shift,
            ..
        } => {
            let sum = indexed(ctx, vcode, base.into(), index.into(), shift, bits)?;
            trace!("indexed = {:?}", sum);
            let simm32: i64 = simm32.into();
            let simm32: u64 = simm32 as u64;
            let offset = Fact::constant(bits, simm32);
            let sum = ctx.add(&sum, &offset, bits)?;
            trace!("sum = {:?}", sum);
            Some(sum)
        }
        Amode::RipRelative { .. } => None,
    }
}

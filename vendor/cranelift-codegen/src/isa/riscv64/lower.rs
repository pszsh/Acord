use crate::ir::Inst as IRInst;
use crate::isa::riscv64::inst::*;
use crate::isa::riscv64::{RiscvBackend, RiscvXlen};
use crate::machinst::*;
pub mod isle;


impl<X: RiscvXlen> LowerBackend for RiscvBackend<X> {
    type MInst = InstAndKind<X>;

    fn lower(&self, ctx: &mut Lower<InstAndKind<X>>, ir_inst: IRInst) -> Option<InstOutput> {
        isle::lower(ctx, self, ir_inst)
    }

    fn lower_branch(
        &self,
        ctx: &mut Lower<InstAndKind<X>>,
        ir_inst: IRInst,
        targets: &[MachLabel],
    ) -> Option<()> {
        isle::lower_branch(ctx, self, ir_inst, targets)
    }

    fn maybe_pinned_reg(&self) -> Option<Reg> {
        None
    }
}

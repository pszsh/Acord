use std::borrow::Cow;

use clif_optimize::Overlaps;
use rustc_index::bit_set::{BitMatrix, DenseBitSet};
use rustc_middle::mir::{Body, Location, Statement, Terminator, traversal};
use rustc_mir_dataflow::impls::{MaybeStorageLive, always_storage_live_locals};
use rustc_mir_dataflow::{Analysis, ResultsVisitor, visit_results};

use crate::prelude::*;

pub(crate) fn overlaps(fx: &FunctionCx<'_, '_, '_>) -> Overlaps {
    let slots: Vec<(StackSlot, Local)> =
        fx.local_map.iter_enumerated().filter_map(|(local, place)| Some((place.stack_slot()?, local))).collect();
    if slots.len() < 2 {
        return Overlaps::default();
    }
    let mut held = DenseBitSet::new_empty(fx.mir.local_decls.len());
    for &(_, local) in &slots {
        held.insert(local);
    }
    let together = live_together(fx.tcx, fx.mir, &held);
    let ids: Vec<StackSlot> = slots.iter().map(|&(slot, _)| slot).collect();
    Overlaps::new(&ids, |a, b| together.contains(slots[a].1, slots[b].1))
}

fn live_together<'tcx>(tcx: TyCtxt<'tcx>, body: &Body<'tcx>, held: &DenseBitSet<Local>) -> BitMatrix<Local, Local> {
    let always = always_storage_live_locals(body);
    let results = MaybeStorageLive::new(Cow::Borrowed(&always)).iterate_to_fixpoint(tcx, body, None);
    let locals = body.local_decls.len();
    let mut seen = Together {
        held,
        together: BitMatrix::new(locals, locals),
        live: DenseBitSet::new_empty(locals),
        recorded: DenseBitSet::new_empty(locals),
    };
    visit_results(body, traversal::reachable(body).map(|(block, _)| block), &results, &mut seen);
    seen.together
}

struct Together<'a> {
    held: &'a DenseBitSet<Local>,
    together: BitMatrix<Local, Local>,
    live: DenseBitSet<Local>,
    recorded: DenseBitSet<Local>,
}

impl Together<'_> {
    fn record(&mut self, state: &DenseBitSet<Local>) {
        self.live.clone_from(state);
        self.live.intersect(self.held);
        if self.recorded.superset(&self.live) {
            return;
        }
        for local in self.live.iter() {
            self.together.union_row_with(&self.live, local);
        }
        std::mem::swap(&mut self.recorded, &mut self.live);
    }
}

impl<'tcx> ResultsVisitor<'tcx, MaybeStorageLive<'_>> for Together<'_> {
    fn visit_after_early_statement_effect(
        &mut self,
        state: &DenseBitSet<Local>,
        _statement: &Statement<'tcx>,
        _location: Location,
    ) {
        self.record(state);
    }

    fn visit_after_early_terminator_effect(
        &mut self,
        state: &DenseBitSet<Local>,
        _terminator: &Terminator<'tcx>,
        _location: Location,
    ) {
        self.record(state);
    }
}

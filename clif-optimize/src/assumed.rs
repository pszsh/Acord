use cranelift_codegen::ir::{Block, BlockCall, Function, Inst, InstructionData, Opcode, TrapCode};

fn unreachable_code() -> TrapCode {
    TrapCode::user(1).expect("one is a user trap code")
}

fn cannot_stop(func: &Function, inst: Inst) -> bool {
    let data = &func.dfg.insts[inst];
    let opcode = data.opcode();
    if opcode.is_call() || opcode.is_branch() || opcode.is_terminator() || opcode.other_side_effects() {
        return false;
    }
    match data.memflags() {
        Some(flags) => func.dfg.mem_flags[flags].trap_code().is_none(),
        None => !opcode.can_trap(),
    }
}

pub(crate) fn never_reached(func: &Function, block: Block) -> bool {
    let mut seen: Vec<Block> = Vec::new();
    let mut at = block;
    while !seen.contains(&at) {
        seen.push(at);
        let Some(last) = func.layout.last_inst(at) else { return false };
        if !func.layout.block_insts(at).filter(|&inst| inst != last).all(|inst| cannot_stop(func, inst)) {
            return false;
        }
        match func.dfg.insts[last] {
            InstructionData::Trap { opcode: Opcode::Trap, code } => return code == unreachable_code(),
            InstructionData::Jump { destination, .. } => at = destination.block(&func.dfg.value_lists),
            _ => return false,
        }
    }
    false
}

pub(crate) fn assumed(func: &Function, inst: Inst) -> Option<BlockCall> {
    let InstructionData::Brif { blocks: [taken, otherwise], .. } = func.dfg.insts[inst] else { return None };
    let pool = &func.dfg.value_lists;
    match (never_reached(func, taken.block(pool)), never_reached(func, otherwise.block(pool))) {
        (false, true) => Some(taken),
        (true, false) => Some(otherwise),
        _ => None,
    }
}

pub(crate) fn assumed_trap(func: &Function, inst: Inst) -> bool {
    matches!(
        func.dfg.insts[inst],
        InstructionData::CondTrap { opcode: Opcode::Trapz | Opcode::Trapnz, code, .. } if code == unreachable_code()
    )
}

pub(crate) fn assumption(func: &Function, inst: Inst) -> bool {
    assumed_trap(func, inst) || assumed(func, inst).is_some()
}

pub fn strip_assumptions(func: &mut Function) -> usize {
    let branches: Vec<(Inst, BlockCall)> = func
        .layout
        .blocks()
        .filter_map(|block| func.layout.last_inst(block))
        .filter_map(|inst| Some((inst, assumed(func, inst)?)))
        .collect();
    let traps: Vec<Inst> = func
        .layout
        .blocks()
        .flat_map(|block| func.layout.block_insts(block))
        .filter(|&inst| assumed_trap(func, inst))
        .collect();
    for &(inst, destination) in &branches {
        func.dfg.insts[inst] = InstructionData::Jump { opcode: Opcode::Jump, destination };
    }
    for &inst in &traps {
        func.layout.remove_inst(inst);
    }
    branches.len() + traps.len()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{Function, Opcode};
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::strip_assumptions;
    use crate::decided::decide;

    fn answer(func: &Function, arg: i64) -> i64 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store));
        match interpreter.call_by_name(&func.name.to_string(), &[DataValue::I64(arg)]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn branches(func: &Function) -> usize {
        func.layout
            .blocks()
            .flat_map(|block| func.layout.block_insts(block))
            .filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Brif)
            .count()
    }

    fn tested_after(otherwise: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
    sig0 = ()
    fn0 = u0:1 sig0

block0(v0: i64):
    brif v0, block1, block2

block2 cold:
    {otherwise}

block1:
    v1 = iconst.i64 0
    v2 = icmp eq v0, v1
    brif v2, block3, block4

block3:
    v3 = iconst.i64 7
    return v3

block4:
    return v0
}}
"
        )
    }

    fn settled(otherwise: &str, args: &[i64]) -> (usize, usize, usize, Vec<i64>) {
        let mut func = cranelift_reader::parse_functions(&tested_after(otherwise)).expect("the test's CLIF parses").remove(0);
        let decided = decide(&mut func);
        let stripped = strip_assumptions(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its assumptions stripped passes the verifier");
        (decided, stripped, branches(&func), args.iter().map(|&arg| answer(&func, arg)).collect())
    }

    #[test]
    fn a_value_rust_assumes_nonzero_decides_its_zero_test_and_one_checked_by_a_real_trap_keeps_the_check() {
        assert_eq!(settled("trap user1", &[5]), (1, 1, 0, vec![5]), "the zero side is unreachable");
        assert_eq!(settled("trap user2", &[5]), (1, 0, 1, vec![5]), "the zero side traps");
    }

    #[test]
    fn an_unreachable_end_seen_through_a_jump_is_assumed_and_one_behind_a_call_is_not() {
        assert_eq!(settled("jump block5\n\nblock5:\n    trap user1", &[5]), (1, 1, 0, vec![5]), "the jump leads only to the unreachable end");
        assert_eq!(settled("call fn0()\n    trap user1", &[5]), (1, 0, 1, vec![5]), "the call may never return");
    }
}

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{Function, Inst, InstBuilder, InstructionData};
use cranelift_codegen::loop_analysis::LoopAnalysis;

fn leaves_by_its_else(func: &Function, loops: &LoopAnalysis, inst: Inst) -> bool {
    let InstructionData::Brif { blocks: [taken, otherwise], .. } = func.dfg.insts[inst] else { return false };
    let Some(block) = func.layout.inst_block(inst) else { return false };
    let Some(inner) = loops.innermost_loop(block) else { return false };
    let pool = &func.dfg.value_lists;
    let (taken, otherwise) = (taken.block(pool), otherwise.block(pool));
    loops.is_in_loop(taken, inner) && taken != loops.loop_header(inner) && !loops.is_in_loop(otherwise, inner)
}

pub(crate) fn continue_loops_in_place(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let mut loops = LoopAnalysis::new();
    loops.compute(func, &cfg, &domtree);
    let flipped: Vec<Inst> = func
        .layout
        .blocks()
        .filter_map(|block| func.layout.last_inst(block))
        .filter(|&inst| leaves_by_its_else(func, &loops, inst))
        .collect();
    for &inst in &flipped {
        let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[inst] else {
            unreachable!("a flipped branch is a brif")
        };
        let zero = FuncCursor::new(func).at_inst(inst).ins().icmp_imm_u(IntCC::Equal, arg, 0);
        func.dfg.insts[inst] = InstructionData::Brif {
            opcode: cranelift_codegen::ir::Opcode::Brif,
            arg: zero,
            blocks: [otherwise, taken],
        };
    }
    flipped.len()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::{Function, InstructionData};
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::continue_loops_in_place;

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

    fn else_of(func: &Function, block: &str) -> String {
        let block = func.layout.blocks().find(|b| b.to_string() == block).expect("the block exists");
        let last = func.layout.last_inst(block).expect("the block ends in a branch");
        let InstructionData::Brif { blocks: [_, otherwise], .. } = func.dfg.insts[last] else { panic!("the block ends in a brif") };
        otherwise.block(&func.dfg.value_lists).to_string()
    }

    fn laid_out(text: &str, tested: &str) -> (usize, String, i64) {
        let mut func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
        let before = answer(&func, 7);
        let flipped = continue_loops_in_place(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the function with its branches flipped passes the verifier");
        let after = answer(&func, 7);
        assert_eq!(after, before, "flipping a branch keeps the answer");
        (flipped, else_of(&func, tested), after)
    }

    const TESTED_AT_THE_TOP: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    jump block1(v1, v1)

block1(v2: i64, v3: i64):
    v4 = icmp slt v2, v0
    brif v4, block2, block3

block2:
    v5 = iadd v3, v2
    v7 = iconst.i64 1
    v6 = iadd v2, v7
    jump block1(v6, v5)

block3:
    return v3
}
";

    const TESTED_AT_THE_BOTTOM: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    jump block1(v1, v1)

block1(v2: i64, v3: i64):
    v5 = iadd v3, v2
    v7 = iconst.i64 1
    v6 = iadd v2, v7
    v4 = icmp slt v6, v0
    brif v4, block1(v6, v5), block3

block3:
    return v5
}
";

    #[test]
    fn a_loop_tested_at_its_top_continues_by_its_else_and_one_tested_at_its_bottom_keeps_its_back_edge_taken() {
        assert_eq!(laid_out(TESTED_AT_THE_TOP, "block1"), (1, "block2".to_string(), 21), "the body follows the test");
        assert_eq!(laid_out(TESTED_AT_THE_BOTTOM, "block1"), (0, "block3".to_string(), 21), "the back edge stays taken");
    }
}

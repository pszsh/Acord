use std::collections::{HashMap, HashSet};

use cranelift_codegen::ir::{Block, BlockArg, BlockCall, Function, Inst, InstructionData, Opcode, ValueDef};

#[derive(Clone, Copy)]
struct Fork {
    on: usize,
    taken: BlockCall,
    otherwise: BlockCall,
}

fn fork_of(func: &Function, block: Block) -> Option<Fork> {
    let inst = func.layout.first_inst(block)?;
    let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[inst] else { return None };
    let arg = func.dfg.resolve_aliases(arg);
    let on = func.dfg.block_params(block).iter().position(|&param| param == arg)?;
    Some(Fork { on, taken, otherwise })
}

fn constant(func: &Function, arg: BlockArg) -> Option<i64> {
    let BlockArg::Value(value) = arg else { return None };
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn through(func: &mut Function, call: BlockCall, forks: &HashMap<Block, Fork>) -> Option<BlockCall> {
    let pool = &func.dfg.value_lists;
    let fork_block = call.block(pool);
    let fork = *forks.get(&fork_block)?;
    let given: Vec<BlockArg> = call.args(pool).collect();
    let chosen = match constant(func, given[fork.on])? {
        0 => fork.otherwise,
        _ => fork.taken,
    };
    let params = func.dfg.block_params(fork_block);
    let args: Vec<BlockArg> = chosen
        .args(pool)
        .map(|arg| match arg {
            BlockArg::Value(value) => {
                let value = func.dfg.resolve_aliases(value);
                params.iter().position(|&param| param == value).map_or(arg, |at| given[at])
            }
            other => other,
        })
        .collect();
    let to = chosen.block(pool);
    Some(func.dfg.block_call(to, &args))
}

fn redirect(func: &mut Function, inst: Inst, forks: &HashMap<Block, Fork>) -> usize {
    let calls: Vec<BlockCall> = match func.dfg.insts[inst] {
        InstructionData::Jump { destination, .. } => vec![destination],
        InstructionData::Brif { blocks, .. } => blocks.to_vec(),
        _ => return 0,
    };
    let mut moved = 0;
    for (at, call) in calls.into_iter().enumerate() {
        let Some(direct) = through(func, call, forks) else { continue };
        match &mut func.dfg.insts[inst] {
            InstructionData::Jump { destination, .. } => *destination = direct,
            InstructionData::Brif { blocks, .. } => blocks[at] = direct,
            _ => unreachable!("only a jump or a brif is redirected"),
        }
        moved += 1;
    }
    moved
}

fn read_elsewhere(func: &Function) -> HashSet<Block> {
    let mut read = HashSet::new();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            for value in func.dfg.inst_values(inst) {
                if let ValueDef::Param(owner, _) = func.dfg.value_def(func.dfg.resolve_aliases(value))
                    && (owner != block || func.layout.last_inst(block) != Some(inst))
                {
                    read.insert(owner);
                }
            }
        }
    }
    read
}

pub fn thread(func: &mut Function) -> usize {
    let read = read_elsewhere(func);
    let forks: HashMap<Block, Fork> = func
        .layout
        .blocks()
        .filter(|block| !read.contains(block))
        .filter_map(|block| fork_of(func, block).map(|fork| (block, fork)))
        .collect();
    let branches: Vec<Inst> = func.layout.blocks().filter_map(|block| func.layout.last_inst(block)).collect();
    branches.into_iter().map(|inst| redirect(func, inst, &forks)).sum()
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::thread;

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

    fn threaded(text: &str, args: &[i64]) -> (usize, Vec<i64>) {
        let mut func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
        let before: Vec<i64> = args.iter().map(|&arg| answer(&func, arg)).collect();
        let moved = thread(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the threaded function passes the verifier");
        let after: Vec<i64> = args.iter().map(|&arg| answer(&func, arg)).collect();
        assert_eq!(after, before, "threading leaves every answer as it was");
        (moved, after)
    }

    const FLAG_GIVEN: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i64 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i64 0
    jump block3(v0, v5)

block3(v6: i64, v7: i64):
    brif v7, block4, block5(v6)

block4:
    v8 = iconst.i64 -1
    return v8

block5(v9: i64):
    return v9
}
";

    const FLAG_COMPUTED: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i64 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i64 7
    v10 = band v0, v5
    jump block3(v0, v10)

block3(v6: i64, v7: i64):
    brif v7, block4, block5(v6)

block4:
    v8 = iconst.i64 -1
    return v8

block5(v9: i64):
    return v9
}
";

    const JOIN_DOING_WORK: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i64 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i64 0
    jump block3(v0, v5)

block3(v6: i64, v7: i64):
    v11 = iadd v0, v0
    brif v7, block4, block5(v11)

block4:
    v8 = iconst.i64 -1
    return v8

block5(v9: i64):
    return v9
}
";

    const VALUE_READ_PAST_THE_BRANCH: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i64 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i64 0
    jump block3(v0, v5)

block3(v6: i64, v7: i64):
    brif v7, block4, block5

block4:
    v8 = iconst.i64 -1
    return v8

block5:
    return v6
}
";

    const FLAG_THROUGH_AN_ALIAS: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i64 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i64 0
    jump block3(v0, v5)

block3(v6: i64, v7: i64):
    v20 -> v7
    v21 -> v6
    brif v20, block4, block5(v21)

block4:
    v8 = iconst.i64 -1
    return v8

block5(v9: i64):
    return v9
}
";

    #[test]
    fn a_jump_handing_a_branch_its_answer_goes_straight_to_the_side_it_picks() {
        assert_eq!(threaded(FLAG_THROUGH_AN_ALIAS, &[5, -3]), (2, vec![5, -1]));
        assert_eq!(threaded(FLAG_GIVEN, &[5, -3]), (2, vec![5, -1]));
        assert_eq!(threaded(FLAG_COMPUTED, &[8, 5, -3]), (1, vec![8, -1, -1]));
        assert_eq!(threaded(JOIN_DOING_WORK, &[5, -3]), (0, vec![10, -1]));
        assert_eq!(threaded(VALUE_READ_PAST_THE_BRANCH, &[5, -3]), (0, vec![5, -1]));
    }
}

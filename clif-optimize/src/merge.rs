use rustc_hash::FxHashMap as HashMap;

use cranelift_codegen::ir::{Block, BlockArg, Function, Inst, InstructionData, Value};

fn entries(func: &Function) -> HashMap<Block, usize> {
    let mut count: HashMap<Block, usize> = HashMap::default();
    let pool = &func.dfg.value_lists;
    for block in func.layout.blocks() {
        let Some(last) = func.layout.last_inst(block) else { continue };
        for call in func.dfg.insts[last].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables) {
            *count.entry(call.block(pool)).or_default() += 1;
        }
    }
    count
}

fn straight_into(func: &Function, block: Block, entries: &HashMap<Block, usize>) -> Option<(Inst, Block, Vec<Value>)> {
    let last = func.layout.last_inst(block)?;
    let InstructionData::Jump { destination, .. } = func.dfg.insts[last] else { return None };
    let pool = &func.dfg.value_lists;
    let next = destination.block(pool);
    if next == block
        || Some(next) == func.layout.entry_block()
        || entries.get(&next) != Some(&1)
        || func.layout.is_cold(next) != func.layout.is_cold(block)
    {
        return None;
    }
    let args = destination
        .args(pool)
        .map(|arg| match arg {
            BlockArg::Value(value) => Some(value),
            _ => None,
        })
        .collect::<Option<Vec<Value>>>()?;
    Some((last, next, args))
}

pub fn merge_straight_blocks(func: &mut Function) -> usize {
    let entries = entries(func);
    let mut merged = 0;
    let blocks: Vec<Block> = func.layout.blocks().collect();
    for block in blocks {
        if !func.layout.is_block_inserted(block) {
            continue;
        }
        while let Some((jump, next, args)) = straight_into(func, block, &entries) {
            let params = func.dfg.block_params(next).to_vec();
            func.dfg.detach_block_params(next);
            for (param, arg) in params.into_iter().zip(args) {
                func.dfg.change_to_alias(param, arg);
            }
            func.layout.remove_inst(jump);
            let moved: Vec<Inst> = func.layout.block_insts(next).collect();
            for inst in moved {
                func.layout.remove_inst(inst);
                func.layout.append_inst(inst, block);
            }
            func.layout.remove_block(next);
            merged += 1;
        }
    }
    if merged > 0 {
        func.dfg.resolve_all_aliases();
    }
    merged
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::merge_straight_blocks;

    fn answer(func: &cranelift_codegen::ir::Function, arg: i64) -> i64 {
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

    fn merged(mark: &str) -> (usize, usize, Vec<i64>) {
        let text = format!(
            "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    brif v0, block1, block2

block1:
    v1 = iconst.i64 -1
    jump block3(v1)

block3(v2: i64){mark}:
    v3 = iconst.i64 2
    v4 = imul v2, v3
    return v4

block2:
    return v0
}}
"
        );
        let mut func = cranelift_reader::parse_functions(&text).expect("the test's CLIF parses").remove(0);
        let count = merge_straight_blocks(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the merged function passes the verifier");
        (count, func.layout.blocks().count(), vec![answer(&func, 5), answer(&func, 0)])
    }

    #[test]
    fn a_block_entered_only_by_a_jump_joins_the_block_before_it_unless_one_of_them_is_cold() {
        assert_eq!(merged(""), (1, 3, vec![-2, 0]), "a block entered by one jump joins the jump's block");
        assert_eq!(merged(" cold"), (0, 4, vec![-2, 0]), "a cold block stays apart from the warm block jumping to it");
    }
}

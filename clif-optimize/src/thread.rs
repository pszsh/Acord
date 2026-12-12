use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{Block, BlockArg, BlockCall, Function, Inst, InstBuilder, InstructionData, Opcode, StackSlot, Type, Value, ValueDef};

use crate::demote::{demotable, demote, stored};
use crate::promote::{promote_stack_slots, shares_branch_tables};

#[derive(Clone)]
struct Fork {
    on: usize,
    chain: Vec<Inst>,
    taken: BlockCall,
    otherwise: BlockCall,
    demoted: Vec<(usize, StackSlot)>,
}

fn defined_in(func: &Function, value: Value) -> Option<Block> {
    match func.dfg.value_def(value) {
        ValueDef::Result(inst, _) => func.layout.inst_block(inst),
        ValueDef::Param(block, _) => Some(block),
        _ => None,
    }
}

fn read_outside(func: &Function) -> HashMap<Value, Vec<Inst>> {
    let mut read: HashMap<Value, Vec<Inst>> = HashMap::default();
    for block in func.layout.blocks() {
        for inst in func.layout.block_insts(block) {
            for value in func.dfg.inst_values(inst) {
                let value = func.dfg.resolve_aliases(value);
                if defined_in(func, value) != Some(block) {
                    let readers = read.entry(value).or_default();
                    if readers.last() != Some(&inst) {
                        readers.push(inst);
                    }
                }
            }
        }
    }
    read
}

fn is_constant(func: &Function, inst: Inst) -> bool {
    matches!(func.dfg.insts[inst], InstructionData::UnaryImm { opcode: Opcode::Iconst, .. })
}

fn chained(func: &Function, inst: Inst) -> bool {
    matches!(
        func.dfg.insts[inst],
        InstructionData::Unary { opcode: Opcode::Uextend | Opcode::Sextend | Opcode::Ireduce, .. }
            | InstructionData::IntCompare { opcode: Opcode::Icmp, .. }
    )
}

fn fork_of(func: &Function, block: Block, read: &HashMap<Value, Vec<Inst>>) -> Option<Fork> {
    let insts: Vec<Inst> = func.layout.block_insts(block).collect();
    let (&last, body) = insts.split_last()?;
    let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { return None };
    let chain: Vec<Inst> = body.iter().copied().filter(|&inst| !is_constant(func, inst)).collect();
    if !chain.iter().all(|&inst| chained(func, inst)) {
        return None;
    }
    let mut tested = func.dfg.resolve_aliases(arg);
    for &inst in chain.iter().rev() {
        if func.dfg.first_result(inst) != tested {
            return None;
        }
        let from: Vec<Value> = func.dfg.inst_args(inst).iter().map(|&v| func.dfg.resolve_aliases(v)).filter(|&v| constant_value(func, v).is_none()).collect();
        let [from] = from[..] else { return None };
        tested = from;
    }
    let on = func.dfg.block_params(block).iter().position(|&param| param == tested)?;
    if body.iter().flat_map(|&inst| func.dfg.inst_results(inst)).any(|value| read.contains_key(value)) {
        return None;
    }
    if func.dfg.block_params(block).iter().any(|&param| read.contains_key(&param) && !demotable(func, param)) {
        return None;
    }
    Some(Fork { on, chain, taken, otherwise, demoted: Vec::new() })
}

fn constant_value(func: &Function, value: Value) -> Option<i64> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    match func.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

fn constant(func: &Function, arg: BlockArg) -> Option<i64> {
    let BlockArg::Value(value) = arg else { return None };
    constant_value(func, value)
}

fn signed(bits: i64, ty: Type) -> i128 {
    let shift = 128 - ty.bits().clamp(1, 64);
    (i128::from(bits) << shift) >> shift
}

fn unsigned(bits: i64, ty: Type) -> i128 {
    i128::from(bits) & ((1i128 << ty.bits().clamp(1, 64)) - 1)
}

fn compared(cc: IntCC, a: i64, b: i64, ty: Type) -> bool {
    let (sa, sb, ua, ub) = (signed(a, ty), signed(b, ty), unsigned(a, ty), unsigned(b, ty));
    match cc {
        IntCC::Equal => ua == ub,
        IntCC::NotEqual => ua != ub,
        IntCC::SignedLessThan => sa < sb,
        IntCC::SignedLessThanOrEqual => sa <= sb,
        IntCC::SignedGreaterThan => sa > sb,
        IntCC::SignedGreaterThanOrEqual => sa >= sb,
        IntCC::UnsignedLessThan => ua < ub,
        IntCC::UnsignedLessThanOrEqual => ua <= ub,
        IntCC::UnsignedGreaterThan => ua > ub,
        IntCC::UnsignedGreaterThanOrEqual => ua >= ub,
    }
}

fn decided(func: &Function, fork: &Fork, given: i64) -> Option<bool> {
    let mut known = given;
    for &inst in &fork.chain {
        let result_ty = func.dfg.value_type(func.dfg.first_result(inst));
        known = match func.dfg.insts[inst] {
            InstructionData::Unary { opcode: Opcode::Uextend, arg } => unsigned(known, func.dfg.value_type(arg)) as i64,
            InstructionData::Unary { opcode: Opcode::Sextend, arg } => signed(known, func.dfg.value_type(arg)) as i64,
            InstructionData::Unary { opcode: Opcode::Ireduce, .. } => unsigned(known, result_ty) as i64,
            InstructionData::IntCompare { args: [a, b], cond, .. } => {
                let ty = func.dfg.value_type(a);
                let (x, y) = match (constant_value(func, a), constant_value(func, b)) {
                    (None, Some(k)) => (known, k),
                    (Some(k), None) => (k, known),
                    _ => return None,
                };
                i64::from(compared(cond, x, y, ty))
            }
            _ => return None,
        };
    }
    Some(known != 0)
}

type Forwarders = HashMap<Block, BlockCall>;

fn forwarded(func: &Function, block: Block, read: &HashMap<Value, Vec<Inst>>) -> Option<BlockCall> {
    let only = func.layout.first_inst(block)?;
    if func.layout.last_inst(block) != Some(only) || func.layout.entry_block() == Some(block) {
        return None;
    }
    if func.dfg.block_params(block).iter().any(|param| read.contains_key(param)) {
        return None;
    }
    let InstructionData::Jump { destination, .. } = func.dfg.insts[only] else { return None };
    (destination.block(&func.dfg.value_lists) != block).then_some(destination)
}

fn forwarders(func: &Function, read: &HashMap<Value, Vec<Inst>>) -> Forwarders {
    func.layout.blocks().filter_map(|block| Some((block, forwarded(func, block, read)?))).collect()
}

fn destination(func: &Function, call: BlockCall, forwarders: &Forwarders) -> (Block, Vec<BlockArg>) {
    let pool = &func.dfg.value_lists;
    let mut block = call.block(pool);
    let mut given: Vec<BlockArg> = call.args(pool).collect();
    for _ in 0..func.dfg.num_blocks() {
        let Some(&next) = forwarders.get(&block) else { break };
        let params = func.dfg.block_params(block);
        let mut passed = Vec::new();
        for arg in next.args(pool) {
            let BlockArg::Value(value) = arg else { return (block, given) };
            let value = func.dfg.resolve_aliases(value);
            passed.push(params.iter().position(|&param| param == value).map_or(arg, |at| given[at]));
        }
        block = next.block(pool);
        given = passed;
    }
    (block, given)
}

fn chosen(func: &Function, call: BlockCall, forks: &HashMap<Block, Fork>, forwarders: &Forwarders) -> Option<BlockCall> {
    let (block, given) = destination(func, call, forwarders);
    let fork = forks.get(&block)?;
    let chosen = match decided(func, fork, constant(func, given[fork.on])?)? {
        false => fork.otherwise,
        true => fork.taken,
    };
    Some(chosen)
}

fn through(func: &mut Function, call: BlockCall, forks: &HashMap<Block, Fork>, forwarders: &Forwarders) -> Option<BlockCall> {
    let chosen = chosen(func, call, forks, forwarders)?;
    let pool = &func.dfg.value_lists;
    let (fork_block, given) = destination(func, call, forwarders);
    let fork = &forks[&fork_block];
    let params = func.dfg.block_params(fork_block);
    let mut args: Vec<BlockArg> = Vec::new();
    for arg in chosen.args(pool) {
        args.push(match arg {
            BlockArg::Value(value) => {
                let value = func.dfg.resolve_aliases(value);
                if matches!(func.dfg.value_def(value), ValueDef::Result(..)) && defined_in(func, value) == Some(fork_block) {
                    return None;
                }
                params.iter().position(|&param| param == value).map_or(arg, |at| given[at])
            }
            other => other,
        });
    }
    let to = chosen.block(pool);
    if fork.demoted.is_empty() {
        return Some(func.dfg.block_call(to, &args));
    }
    let carried: Vec<(Value, StackSlot)> = fork
        .demoted
        .iter()
        .map(|&(at, slot)| match given[at] {
            BlockArg::Value(value) => Some((value, slot)),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let edge = func.dfg.make_block();
    func.layout.insert_block_after(edge, fork_block);
    if func.layout.is_cold(to) {
        func.layout.set_cold(edge);
    }
    let mut cursor = FuncCursor::new(func).at_bottom(edge);
    for (value, slot) in carried {
        stored(&mut cursor, value, slot);
    }
    cursor.ins().jump(to, &args);
    Some(func.dfg.block_call(edge, &[]))
}

fn redirect(func: &mut Function, inst: Inst, forks: &HashMap<Block, Fork>, forwarders: &Forwarders) -> usize {
    let calls: Vec<BlockCall> = match func.dfg.insts[inst] {
        InstructionData::Jump { destination, .. } => vec![destination],
        InstructionData::Brif { blocks, .. } => blocks.to_vec(),
        _ => return 0,
    };
    let mut moved = 0;
    for (at, call) in calls.into_iter().enumerate() {
        let Some(direct) = through(func, call, forks, forwarders) else { continue };
        match &mut func.dfg.insts[inst] {
            InstructionData::Jump { destination, .. } => *destination = direct,
            InstructionData::Brif { blocks, .. } => blocks[at] = direct,
            _ => unreachable!("only a jump or a brif is redirected"),
        }
        moved += 1;
    }
    moved
}

fn passes_any(func: &Function, fork: &Fork, values: &HashSet<Value>) -> bool {
    let pool = &func.dfg.value_lists;
    [fork.taken, fork.otherwise].iter().flat_map(|call| call.args(pool)).any(|arg| match arg {
        BlockArg::Value(value) => values.contains(&func.dfg.resolve_aliases(value)),
        _ => false,
    })
}

fn decidable(func: &Function, forks: &HashMap<Block, Fork>, forwarders: &Forwarders, branches: &[Inst]) -> HashSet<Block> {
    branches
        .iter()
        .flat_map(|&inst| func.dfg.insts[inst].branch_destination(&func.dfg.jump_tables, &func.dfg.exception_tables).to_vec())
        .filter(|&call| chosen(func, call, forks, forwarders).is_some())
        .map(|call| destination(func, call, forwarders).0)
        .collect()
}

pub fn thread(func: &mut Function) -> usize {
    let read = read_outside(func);
    let mut forks: HashMap<Block, Fork> =
        func.layout.blocks().filter_map(|block| fork_of(func, block, &read).map(|fork| (block, fork))).collect();
    let forwarders = forwarders(func, &read);
    let branches: Vec<Inst> = func.layout.blocks().filter_map(|block| func.layout.last_inst(block)).collect();
    let decidable = decidable(func, &forks, &forwarders, &branches);
    let can_demote = !shares_branch_tables(func);
    forks.retain(|block, _| {
        decidable.contains(block)
            && (can_demote || func.dfg.block_params(*block).iter().all(|param| !read.contains_key(param)))
    });
    let demoting: HashSet<Value> =
        forks.keys().flat_map(|&block| func.dfg.block_params(block).iter().copied()).filter(|param| read.contains_key(param)).collect();
    forks.retain(|_, fork| !passes_any(func, fork, &demoting));
    let mut demoted = 0;
    for (&block, fork) in forks.iter_mut() {
        for (at, param) in func.dfg.block_params(block).to_vec().into_iter().enumerate() {
            if let Some(readers) = read.get(&param) {
                fork.demoted.push((at, demote(func, param, readers)));
                demoted += 1;
            }
        }
    }
    let forwarders = if demoted > 0 { self::forwarders(func, &read) } else { forwarders };
    let moved: usize = branches.into_iter().map(|inst| redirect(func, inst, &forks, &forwarders)).sum();
    if demoted > 0 {
        promote_stack_slots(func);
    }
    moved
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

    fn constant_in_the_test(passed: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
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
    v9 = iconst.i64 0
    v10 = icmp eq v7, v9
    brif v10, block5({passed}), block4

block4:
    v8 = iconst.i64 -1
    return v8

block5(v11: i64):
    return v11
}}
"
        )
    }

    fn passed_on(middle: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
    ss0 = explicit_slot 8

block0(v0: i64):
    v20 = stack_addr.i64 ss0
    v21 = iconst.i64 0
    store notrap v21, v20
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    v3 = iconst.i8 1
    jump block6(v3)

block2:
    v5 = iconst.i8 0
    jump block6(v5)

block6(v12: i8):
    {middle}
    jump block3(v12)

block3(v7: i8):
    brif v7, block4, block5(v0)

block4:
    v8 = iconst.i64 -1
    return v8

block5(v9: i64):
    v23 = load.i64 notrap v20
    v24 = iadd v9, v23
    return v24
}}
"
        )
    }

    fn forwarding(second: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    v20 = iconst.i64 1
    v21 = iconst.i8 9
    brif v2, block1, block2

block1:
    v3 = iconst.i8 1
    jump block7(v3)

block2:
    v5 = iconst.i8 0
    jump block7(v5)

block7(v12: i8):
    brif v12, block9, block8

block8:
    v30 = iconst.i64 7
    return v30

block9:
    jump block6

block6:
    jump block3(v20, {second})

block3(v7: i64, v8: i8):
    brif v7, block5(v8), block4

block4:
    v31 = iconst.i64 -1
    return v31

block5(v9: i8):
    v10 = uextend.i64 v9
    return v10
}}
"
        )
    }

    #[test]
    fn a_block_jumping_on_with_a_parameter_that_is_moved_to_a_slot_stops_being_looked_through_and_one_jumping_on_with_an_earlier_value_does_not() {
        assert_eq!(threaded(&forwarding("v12"), &[-3, 5]), (3, vec![1, 7]), "the block passes on the decided flag, which is read from a slot once moved there, so only its own jump goes past the second test");
        assert_eq!(threaded(&forwarding("v21"), &[-3, 5]), (5, vec![9, 7]), "the block passes on a value of the entry block and is still only a jump, so the first test's branch and both blocks that only jump go past the second test too");
    }

    #[test]
    fn a_flag_passed_on_by_a_block_that_only_jumps_decides_the_branch_and_one_passed_on_by_a_block_that_stores_does_not() {
        assert_eq!(threaded(&passed_on(""), &[-3, 5]), (2, vec![-1, 5]), "a block holding only its jump is looked through");
        assert_eq!(
            threaded(&passed_on("v22 = iconst.i64 10\n    store notrap v22, v20"), &[-3, 5]),
            (0, vec![-1, 15]),
            "a block that stores before its jump has to run, so its predecessors still go through it"
        );
    }

    #[test]
    fn a_constant_beside_the_test_leaves_the_branch_decidable_unless_the_branch_passes_it_on() {
        assert_eq!(
            threaded(&constant_in_the_test("v6"), &[5, -3]),
            (2, vec![5, -1]),
            "the test compares with a constant made in its own block"
        );
        assert_eq!(
            threaded(&constant_in_the_test("v9"), &[5, -3]),
            (1, vec![0, -1]),
            "the side the flag picks is handed that constant"
        );
    }

    fn fork_and_flag(chain: &str, flag: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp slt v0, v1
    v9 = iconst.i64 0
    brif v2, block1, block2

block1:
    v3 = iconst.i8 1
    v4 = iconst.i64 100
    jump block3(v4, v3)

block2:
    v5 = iconst.i8 0
    jump block3(v0, v5)

block3(v6: i64, v7: i8):
    v8 = uextend.i64 v7
{chain}
    v10 = icmp eq {flag}, v9
    brif v10, block5(v6), block4

block4:
    v11 = iconst.i64 -1
    return v11

block5(v12: i64):
    return v12
}}
"
        )
    }

    #[test]
    fn a_flag_widened_and_compared_still_decides_the_branch_unless_something_else_works_on_it_first() {
        assert_eq!(
            threaded(&fork_and_flag("", "v8"), &[5, -3]),
            (2, vec![5, -1]),
            "a flag widened and compared with zero is decided on both ways in"
        );
        assert_eq!(
            threaded(&fork_and_flag("    v13 = iadd v8, v8", "v13"), &[5, -3]),
            (0, vec![5, -1]),
            "a flag doubled before the compare is not followed through"
        );
    }

    fn second_fork_passing(passed: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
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
    v9 = iconst.i64 1
    jump block6(v6, v9)

block6(v10: i64, v11: i64):
    brif v11, block7({passed}), block8(v10)

block7(v12: i64):
    return v12

block8(v13: i64):
    return v13
}}
"
        )
    }

    #[test]
    fn a_branch_passing_a_value_that_goes_through_a_slot_is_left_alone_and_one_passing_its_own_is_not() {
        assert_eq!(
            threaded(&second_fork_passing("v6"), &[5, -3]),
            (2, vec![5, -1]),
            "the second branch passes the first branch's value, which is read past it"
        );
        assert_eq!(
            threaded(&second_fork_passing("v10"), &[5, -3]),
            (3, vec![5, -1]),
            "the second branch passes its own value"
        );
    }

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
        assert_eq!(threaded(VALUE_READ_PAST_THE_BRANCH, &[5, -3]), (2, vec![5, -1]));
    }
}

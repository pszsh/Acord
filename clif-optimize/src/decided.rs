use rustc_hash::FxHashMap as HashMap;

use cranelift_codegen::dominator_tree::DominatorTree;
use cranelift_codegen::flowgraph::ControlFlowGraph;
use cranelift_codegen::ir::condcodes::{CondCode, IntCC};
use cranelift_codegen::ir::{Block, Function, InstructionData, Opcode, Value, ValueDef};

#[derive(Clone, Copy)]
struct Span {
    low: u64,
    high: u64,
}

#[derive(Clone, Default)]
struct Facts {
    truth: HashMap<Value, bool>,
    spans: HashMap<Value, Span>,
}

fn constant(func: &Function, value: Value) -> Option<u64> {
    if func.dfg.value_type(value).bits() > 64 {
        return None;
    }
    let ValueDef::Result(inst, _) = func.dfg.value_def(func.dfg.resolve_aliases(value)) else { return None };
    let InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } = func.dfg.insts[inst] else { return None };
    Some(imm.bits() as u64 & largest(func, value))
}

fn largest(func: &Function, value: Value) -> u64 {
    match func.dfg.value_type(value).bits() {
        64 => u64::MAX,
        bits => (1u64 << bits) - 1,
    }
}

fn against_constant(func: &Function, cond: Value) -> Option<(IntCC, Value, u64)> {
    let ValueDef::Result(inst, _) = func.dfg.value_def(cond) else { return None };
    let InstructionData::IntCompare { opcode: Opcode::Icmp, args: [a, b], cond: cc } = func.dfg.insts[inst] else { return None };
    match (constant(func, a), constant(func, b)) {
        (None, Some(k)) => Some((cc, func.dfg.resolve_aliases(a), k)),
        (Some(k), None) => Some((cc.swap_args(), func.dfg.resolve_aliases(b), k)),
        _ => None,
    }
}

fn narrowed(span: Span, cc: IntCC, k: u64) -> Span {
    let Span { low, high } = span;
    match cc {
        IntCC::Equal => Span { low: low.max(k), high: high.min(k) },
        IntCC::NotEqual if k == low && low < high => Span { low: low + 1, high },
        IntCC::NotEqual if k == high && low < high => Span { low, high: high - 1 },
        IntCC::UnsignedLessThan if k > 0 => Span { low, high: high.min(k - 1) },
        IntCC::UnsignedLessThanOrEqual => Span { low, high: high.min(k) },
        IntCC::UnsignedGreaterThan if k < u64::MAX => Span { low: low.max(k + 1), high },
        IntCC::UnsignedGreaterThanOrEqual => Span { low: low.max(k), high },
        _ => span,
    }
}

fn holds_within(span: Span, cc: IntCC, k: u64) -> Option<bool> {
    let Span { low, high } = span;
    match cc {
        IntCC::Equal if low == k && high == k => Some(true),
        IntCC::Equal if k < low || k > high => Some(false),
        IntCC::NotEqual => holds_within(span, IntCC::Equal, k).map(|equal| !equal),
        IntCC::UnsignedLessThan if high < k => Some(true),
        IntCC::UnsignedLessThan if low >= k => Some(false),
        IntCC::UnsignedLessThanOrEqual if high <= k => Some(true),
        IntCC::UnsignedLessThanOrEqual if low > k => Some(false),
        IntCC::UnsignedGreaterThan if low > k => Some(true),
        IntCC::UnsignedGreaterThan if high <= k => Some(false),
        IntCC::UnsignedGreaterThanOrEqual if low >= k => Some(true),
        IntCC::UnsignedGreaterThanOrEqual if high < k => Some(false),
        _ => None,
    }
}

fn narrow(func: &Function, value: Value, cc: IntCC, k: u64, known: &mut Facts) {
    if func.dfg.value_type(value).bits() > 64 {
        return;
    }
    let whole = Span { low: 0, high: largest(func, value) };
    let span = narrowed(known.spans.get(&value).copied().unwrap_or(whole), cc, k);
    if span.low <= span.high {
        known.spans.insert(value, span);
    }
}

fn learn(func: &Function, cond: Value, holds: bool, known: &mut Facts) {
    let cond = func.dfg.resolve_aliases(cond);
    known.truth.insert(cond, holds);
    narrow(func, cond, if holds { IntCC::NotEqual } else { IntCC::Equal }, 0, known);
    if let Some((cc, value, k)) = against_constant(func, cond) {
        narrow(func, value, if holds { cc } else { cc.complement() }, k, known);
    }
    let ValueDef::Result(inst, _) = func.dfg.value_def(cond) else { return };
    if let InstructionData::Binary { opcode: Opcode::Band, args } = func.dfg.insts[inst]
        && holds
    {
        learn(func, args[0], true, known);
        learn(func, args[1], true, known);
    }
}

fn entered_by(func: &Function, cfg: &ControlFlowGraph, block: Block) -> Option<(Value, bool)> {
    let mut preds = cfg.pred_iter(block);
    let only = preds.next()?;
    if preds.next().is_some() {
        return None;
    }
    let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[only.inst] else { return None };
    let pool = &func.dfg.value_lists;
    let (to_taken, to_otherwise) = (taken.block(pool) == block, otherwise.block(pool) == block);
    (to_taken != to_otherwise).then_some((arg, to_taken))
}

fn settled(func: &Function, known: &Facts, cond: Value) -> Option<bool> {
    let cond = func.dfg.resolve_aliases(cond);
    if let Some(&holds) = known.truth.get(&cond) {
        return Some(holds);
    }
    if let Some(value) = constant(func, cond) {
        return Some(value != 0);
    }
    if let Some((cc, value, k)) = against_constant(func, cond)
        && let Some(&span) = known.spans.get(&value)
        && let Some(holds) = holds_within(span, cc, k)
    {
        return Some(holds);
    }
    holds_within(*known.spans.get(&cond)?, IntCC::NotEqual, 0)
}

pub fn decide(func: &mut Function) -> usize {
    let cfg = ControlFlowGraph::with_function(func);
    let domtree = DominatorTree::with_function(func, &cfg);
    let order: Vec<Block> = domtree.cfg_rpo().copied().collect();
    let mut facts: HashMap<Block, Facts> = HashMap::default();
    let mut decided = 0;
    for block in order {
        let mut known = domtree.idom(block).and_then(|up| facts.get(&up)).cloned().unwrap_or_default();
        if let Some((cond, holds)) = entered_by(func, &cfg, block) {
            learn(func, cond, holds, &mut known);
        }
        for inst in func.layout.block_insts(block) {
            if let InstructionData::CondTrap { opcode: opcode @ (Opcode::Trapz | Opcode::Trapnz), arg, .. } = func.dfg.insts[inst] {
                learn(func, arg, opcode == Opcode::Trapz, &mut known);
            }
        }
        if let Some(last) = func.layout.last_inst(block)
            && let InstructionData::Brif { arg, blocks: [taken, otherwise], .. } = func.dfg.insts[last]
            && let Some(holds) = settled(func, &known, arg)
        {
            let destination = if holds { taken } else { otherwise };
            func.dfg.insts[last] = InstructionData::Jump { opcode: Opcode::Jump, destination };
            decided += 1;
        }
        facts.insert(block, known);
    }
    decided
}

#[cfg(test)]
mod tests {
    use cranelift_codegen::data_value::DataValue;
    use cranelift_codegen::ir::Function;
    use cranelift_codegen::settings;
    use cranelift_interpreter::environment::FunctionStore;
    use cranelift_interpreter::interpreter::{Interpreter, InterpreterState};
    use cranelift_interpreter::step::ControlFlow;

    use super::decide;

    const STEPS: u64 = 100_000;

    fn answer(func: &Function, arg: i64) -> i64 {
        let mut store = FunctionStore::default();
        store.add(func.name.to_string(), func);
        let mut interpreter = Interpreter::new(InterpreterState::default().with_function_store(store)).with_fuel(Some(STEPS));
        match interpreter.call_by_name(&func.name.to_string(), &[DataValue::I64(arg)]).expect("the function runs in the interpreter") {
            ControlFlow::Return(results) => match results[0] {
                DataValue::I64(value) => value,
                ref other => panic!("an i64 result, got {other:?}"),
            },
            _ => panic!("the function returns"),
        }
    }

    fn decided(text: &str, args: &[i64]) -> (usize, Vec<i64>) {
        let mut func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
        let before: Vec<i64> = args.iter().map(|&arg| answer(&func, arg)).collect();
        let moved = decide(&mut func);
        cranelift_codegen::verify_function(&func, &settings::Flags::new(settings::builder()))
            .expect("the decided function passes the verifier");
        let after: Vec<i64> = args.iter().map(|&arg| answer(&func, arg)).collect();
        assert_eq!(after, before, "deciding a branch leaves every answer as it was");
        (moved, after)
    }

    fn tested_then_branched_on(compare: &str) -> String {
        format!(
            "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 0
    v5 = iconst.i64 1
    v2 = {compare}
    brif v2, block1, block2

block1:
    brif v0, block3, block4

block2:
    brif v0, block3, block4

block3:
    v3 = iconst.i64 1
    return v3

block4:
    v4 = iconst.i64 2
    return v4
}}
"
        )
    }

    #[test]
    fn a_value_compared_with_zero_decides_a_branch_on_that_value_and_one_compared_with_one_does_not() {
        assert_eq!(
            decided(&tested_then_branched_on("icmp eq v0, v1"), &[0, 7]),
            (2, vec![2, 1]),
            "both sides of a test for zero know whether the value is zero"
        );
        assert_eq!(
            decided(&tested_then_branched_on("icmp ne v1, v0"), &[0, 7]),
            (2, vec![2, 1]),
            "both sides of a test for not zero, with the zero first, know it too"
        );
        assert_eq!(
            decided(&tested_then_branched_on("icmp eq v0, v5"), &[0, 7]),
            (1, vec![2, 1]),
            "a value equal to one is not zero, and one unequal to one may be anything"
        );
    }

    const BOUNDED: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 2
    v2 = icmp ult v0, v1
    brif v2, block1, block2

block1:
    v10 = iconst.i64 9
    return v10

block2:
    v3 = icmp ult v0, v1
    brif v3, block3, block4

block3:
    v11 = iconst.i64 8
    return v11

block4:
    v4 = iconst.i64 0
    v5 = icmp eq v0, v4
    brif v5, block5, block6

block5:
    v12 = iconst.i64 7
    return v12

block6:
    v6 = icmp eq v0, v1
    brif v6, block7, block8

block7:
    v13 = iconst.i64 1
    return v13

block8:
    v14 = iconst.i64 2
    return v14
}
";

    #[test]
    fn a_value_known_to_be_at_least_two_decides_a_second_test_below_two_and_a_test_for_zero_and_not_a_test_for_two() {
        assert_eq!(decided(BOUNDED, &[0, 1, 2, 5]), (2, vec![9, 9, 1, 2]), "past a failed test below two, the value is two or more");
    }

    const ASKED_AGAIN: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    brif v2, block3, block4

block2:
    brif v2, block4, block3

block3:
    v3 = iconst.i64 1
    return v3

block4:
    v4 = iconst.i64 2
    return v4
}
";

    const BOTH_HELD: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    v3 = iconst.i64 0
    v4 = icmp sgt v0, v3
    v5 = band v2, v4
    brif v5, block1, block2

block1:
    brif v4, block3, block2

block2:
    v6 = iconst.i64 2
    return v6

block3:
    v7 = iconst.i64 1
    return v7
}
";

    const ONE_HELD_OF_EITHER: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    v3 = iconst.i64 0
    v4 = icmp sgt v0, v3
    v5 = bor v2, v4
    brif v5, block1, block2

block1:
    brif v4, block3, block2

block2:
    v6 = iconst.i64 2
    return v6

block3:
    v7 = iconst.i64 1
    return v7
}
";

    const ASKED_AFTER_A_JOIN: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block1, block2

block1:
    jump block3

block2:
    jump block3

block3:
    brif v2, block4, block5

block4:
    v3 = iconst.i64 1
    return v3

block5:
    v4 = iconst.i64 2
    return v4
}
";

    #[test]
    fn a_branch_a_dominating_branch_already_decided_is_a_jump_and_one_after_a_join_is_not() {
        assert_eq!(decided(ASKED_AGAIN, &[5, 20]), (2, vec![1, 1]));
        assert_eq!(decided(BOTH_HELD, &[5, 20, -3]), (1, vec![1, 2, 2]));
        assert_eq!(decided(ONE_HELD_OF_EITHER, &[5, 20, -3]), (0, vec![1, 1, 2]));
        assert_eq!(decided(ASKED_AFTER_A_JOIN, &[5, 20]), (0, vec![1, 2]));
    }

    const JOINED_AFTER_ONE_SIDE: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block2, block1

block1:
    jump block2

block2:
    brif v2, block3, block4

block3:
    v3 = iconst.i64 1
    return v3

block4:
    v4 = iconst.i64 2
    return v4
}
";

    const JOINED_BY_BOTH_SIDES: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block2, block1

block1:
    brif v2, block4, block2

block2:
    brif v2, block3, block4

block3:
    v3 = iconst.i64 1
    return v3

block4:
    v4 = iconst.i64 2
    return v4
}
";

    #[test]
    fn a_join_learns_nothing_from_its_first_way_in_even_when_that_is_one_side_of_a_branch() {
        assert_eq!(decided(JOINED_AFTER_ONE_SIDE, &[5, 20]), (0, vec![1, 2]));
        assert_eq!(decided(JOINED_BY_BOTH_SIDES, &[5, 20]), (1, vec![1, 2]));
    }

    const ASKED_INSIDE_THE_LOOP: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    v2 = icmp sgt v0, v1
    brif v2, block1, block4(v1)

block1:
    jump block2(v1, v1)

block2(v3: i64, v4: i64):
    brif v2, block3, block4(v4)

block3:
    v5 = iadd v4, v3
    v9 = iconst.i64 1
    v6 = iadd v3, v9
    v7 = icmp slt v6, v0
    brif v7, block2(v6, v5), block4(v5)

block4(v8: i64):
    return v8
}
";

    const ENTERED_BY_ITS_BACK_EDGE: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 0
    jump block3(v1, v1)

block1(v2: i64, v3: i64):
    v4 = iadd v3, v2
    v11 = iconst.i64 1
    v5 = iadd v2, v11
    v6 = icmp slt v5, v0
    brif v6, block1(v5, v4), block2(v4)

block2(v7: i64):
    return v7

block3(v8: i64, v9: i64):
    v10 = icmp sgt v0, v8
    brif v10, block1(v8, v9), block2(v9)
}
";

    #[test]
    fn a_condition_decided_above_a_loop_is_decided_inside_it_and_a_header_whose_back_edge_comes_first_learns_nothing() {
        assert_eq!(decided(ASKED_INSIDE_THE_LOOP, &[0, 1, 5]), (1, vec![0, 0, 10]));
        assert_eq!(decided(ENTERED_BY_ITS_BACK_EDGE, &[0, 1, 5]), (0, vec![0, 0, 10]));
    }

    const ENTERED_BY_A_TABLE: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    v3 = uextend.i32 v2
    br_table v3, block1, [block1, block2]

block1:
    brif v3, block3, block4

block2:
    brif v3, block3, block4

block3:
    v4 = iconst.i64 1
    return v4

block4:
    v5 = iconst.i64 2
    return v5
}
";

    const ENTERED_BY_A_BRANCH: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    v3 = uextend.i32 v2
    brif v3, block2, block1

block1:
    brif v3, block3, block4

block2:
    brif v3, block3, block4

block3:
    v4 = iconst.i64 1
    return v4

block4:
    v5 = iconst.i64 2
    return v5
}
";

    const RETURNED_TO: &str = "
function u0:0(i64) -> i64 {
    sig0 = (i64) -> i64 tail
    fn0 = u0:1 sig0

block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block4, block1

block1:
    try_call fn0(v0), sig0, block2(ret0), [ default: block3 ]

block2(v3: i64):
    brif v2, block4, block5

block3:
    v4 = iconst.i64 0
    return v4

block4:
    v5 = iconst.i64 1
    return v5

block5:
    v6 = iconst.i64 2
    return v6
}
";

    const JOINED_BY_A_CALL: &str = "
function u0:0(i64) -> i64 {
    sig0 = (i64) -> i64 tail
    fn0 = u0:1 sig0

block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block2(v0), block1

block1:
    try_call fn0(v0), sig0, block2(ret0), [ default: block3 ]

block2(v3: i64):
    brif v2, block4, block5

block3:
    v4 = iconst.i64 0
    return v4

block4:
    v5 = iconst.i64 1
    return v5

block5:
    v6 = iconst.i64 2
    return v6
}
";

    #[test]
    fn a_branch_table_or_a_call_that_can_throw_teaches_nothing_and_a_branch_in_its_place_does() {
        assert_eq!(decided(ENTERED_BY_A_TABLE, &[5, 20]), (0, vec![1, 2]));
        assert_eq!(decided(ENTERED_BY_A_BRANCH, &[5, 20]), (2, vec![1, 2]));
        assert_eq!(decided(RETURNED_TO, &[5]), (1, vec![1]));
        assert_eq!(decided(JOINED_BY_A_CALL, &[5]), (0, vec![1]));
    }

    const KEPT_ARGUMENTS: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    brif v2, block1, block3(v0)

block1:
    v9 = iconst.i64 100
    v10 = iconst.i64 200
    v3 = iadd v0, v9
    v4 = iadd v0, v10
    brif v2, block2(v3, v4), block2(v4, v3)

block2(v5: i64, v6: i64):
    v7 = isub v5, v6
    return v7

block3(v8: i64):
    return v8
}
";

    const SIDES_MEET: &str = "
function u0:0(i64) -> i64 {
block0(v0: i64):
    v1 = iconst.i64 10
    v2 = icmp slt v0, v1
    v9 = iconst.i64 100
    v10 = iconst.i64 200
    v3 = iadd v0, v9
    v4 = iadd v0, v10
    brif v2, block1(v3, v4), block1(v4, v3)

block1(v5: i64, v6: i64):
    brif v2, block2(v5), block3(v6)

block2(v7: i64):
    return v7

block3(v8: i64):
    return v8
}
";

    #[test]
    fn a_decided_branch_keeps_the_taken_sides_arguments_and_a_block_both_sides_reach_learns_nothing() {
        assert_eq!(decided(KEPT_ARGUMENTS, &[5, 20]), (1, vec![-100, 20]));
        assert_eq!(decided(SIDES_MEET, &[5, 20]), (0, vec![105, 120]));
    }
}

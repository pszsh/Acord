use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;

const ARM: &str = "aarch64-apple-darwin";
const X64: &str = "x86_64-unknown-linux-gnu";

const HELD_ACROSS_A_CALL: &str = "
function u0:0(f64, i64) -> f64 apple_aarch64 {
    sig0 = (i64) -> i64 apple_aarch64
    fn0 = u0:1 sig0

block0(v0: f64, v1: i64):
    v2 = fadd v0, v0
    v3 = call fn0(v1)
    v4 = fcvt_from_sint.f64 v3
    v5 = fadd v2, v4
    return v5
}
";

const BESIDE_A_WIDE_VALUE: &str = "
function u0:0(f64, i64) -> f64 apple_aarch64 {
    sig0 = (i64) -> i64 apple_aarch64
    fn0 = u0:1 sig0

block0(v0: f64, v1: i64):
    v2 = fadd v0, v0
    v6 = sextend.i128 v1
    v7 = iadd v6, v6
    v8 = ireduce.i64 v7
    v3 = call fn0(v8)
    v4 = fcvt_from_sint.f64 v3
    v5 = fadd v2, v4
    return v5
}
";

const OVERFLOW_JUST_BEFORE_ITS_BRANCH: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2, v3 = sadd_overflow v0, v1
    brif v3, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    return v2
}
";

const SUM_USED_BEFORE_THE_BRANCH: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2, v3 = sadd_overflow v0, v1
    v5 = imul v2, v2
    brif v3, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    return v5
}
";

const FLAG_USED_TWICE: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2, v3 = sadd_overflow v0, v1
    brif v3, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    v5 = uextend.i64 v3
    v6 = iadd v2, v5
    return v6
}
";

const SUM_TESTED_BY_THE_BRANCH: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2, v3 = sadd_overflow v0, v1
    brif v2, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    v5 = uextend.i64 v3
    return v5
}
";

const DIFFERENCE_JUST_BEFORE_ITS_BRANCH: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2, v3 = ssub_overflow v0, v1
    brif v3, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    return v2
}
";

fn machine_code(target: &str, text: &str) -> String {
    let func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
    let mut flags = settings::builder();
    flags.set("opt_level", "none").expect("opt_level is a Cranelift setting");
    let isa = cranelift_codegen::isa::lookup_by_name(target)
        .expect("the target's backend is built")
        .finish(settings::Flags::new(flags))
        .expect("the target's ISA builds");
    let mut ctx = Context::for_function(func);
    ctx.set_disasm(true);
    ctx.compile(&*isa, &mut ControlPlane::default()).expect("the function compiles");
    ctx.compiled_code().and_then(|code| code.vcode.clone()).expect("the compile kept its disassembly")
}

fn callee_saved_floats(code: &str) -> Vec<String> {
    let mut found: Vec<String> = (8..16)
        .flat_map(|n| ["d", "q", "v"].map(|width| format!("{width}{n}")))
        .filter(|reg| code.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == reg))
        .collect();
    found.sort();
    found
}

fn chosen_against(added: i64, arm: &str) -> String {
    format!(
        "
function u0:0(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {added}
    v3, v4 = sadd_overflow v1, v2
    brif v4, block1, block2

block1 cold:
    v5 = iconst.i64 0
    return v5

block2:
    v10 = iconst.i64 1
    v6 = band v0, v10
{arm}
}}
"
    )
}

const SUM_ARM: &str = "    v7 = select v6, v0, v3
    return v7";
const FLAG_ARM: &str = "    v8 = iconst.i8 3
    v7 = select v6, v8, v4
    v9 = uextend.i64 v7
    return v9";

fn selects(code: &str) -> Vec<String> {
    code.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|mnemonic| ["csel", "csinc"].contains(mnemonic))
        .map(str::to_string)
        .collect()
}

fn checked_against(op: &str, constant: i64) -> String {
    format!(
        "
function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 {constant}
    v2, v3 = {op} v0, v1
    brif v3, block1, block2

block1 cold:
    v4 = iconst.i64 0
    return v4

block2:
    return v2
}}
"
    )
}

const FLAG_WORDS: [&str; 8] = ["adds", "subs", "cset", "b.vs", "addq", "subq", "seto", "jo"];

fn overflow_path(code: &str) -> Vec<String> {
    code.lines()
        .skip_while(|line| line.trim() != "block0:")
        .skip(1)
        .take_while(|line| !line.starts_with("block"))
        .filter_map(|line| {
            let mut words = line.split(|c: char| c.is_whitespace() || c == ',').filter(|word| !word.is_empty());
            let mnemonic = words.next()?;
            FLAG_WORDS.contains(&mnemonic).then(|| match words.find(|word| word.starts_with(['#', '$'])) {
                Some(immediate) => format!("{mnemonic} {immediate}"),
                None => mnemonic.to_string(),
            })
        })
        .collect()
}

#[test]
fn a_float_held_across_a_call_keeps_a_callee_saved_register_unless_a_wider_value_is_beside_it() {
    assert_eq!(callee_saved_floats(&machine_code(ARM, HELD_ACROSS_A_CALL)), vec!["d8".to_string()]);
    assert_eq!(callee_saved_floats(&machine_code(ARM, BESIDE_A_WIDE_VALUE)), Vec::<String>::new());
}

#[test]
fn an_overflow_check_branches_on_the_flag_when_its_operation_sits_just_before_the_branch_and_nothing_else_reads_the_flag() {
    assert_eq!(overflow_path(&machine_code(ARM, OVERFLOW_JUST_BEFORE_ITS_BRANCH)), ["adds", "b.vs"]);
    assert_eq!(overflow_path(&machine_code(ARM, DIFFERENCE_JUST_BEFORE_ITS_BRANCH)), ["subs", "b.vs"]);
    assert_eq!(overflow_path(&machine_code(ARM, SUM_USED_BEFORE_THE_BRANCH)), ["adds", "cset"]);
    assert_eq!(overflow_path(&machine_code(ARM, FLAG_USED_TWICE)), ["adds", "cset"]);
    assert_eq!(overflow_path(&machine_code(ARM, SUM_TESTED_BY_THE_BRANCH)), ["adds", "cset"]);
    assert_eq!(overflow_path(&machine_code(X64, OVERFLOW_JUST_BEFORE_ITS_BRANCH)), ["addq", "jo"]);
    assert_eq!(overflow_path(&machine_code(X64, DIFFERENCE_JUST_BEFORE_ITS_BRANCH)), ["subq", "jo"]);
    assert_eq!(overflow_path(&machine_code(X64, SUM_USED_BEFORE_THE_BRANCH)), ["addq", "seto"]);
    assert_eq!(overflow_path(&machine_code(X64, FLAG_USED_TWICE)), ["addq", "seto"]);
    assert_eq!(overflow_path(&machine_code(X64, SUM_TESTED_BY_THE_BRANCH)), ["addq", "seto"]);
}

#[test]
fn a_checked_add_or_subtract_of_a_constant_that_fits_the_instruction_takes_it_as_an_immediate() {
    let path = |target, op, constant| overflow_path(&machine_code(target, &checked_against(op, constant)));
    assert_eq!(path(ARM, "sadd_overflow", 5), ["adds #5", "b.vs"]);
    assert_eq!(path(ARM, "sadd_overflow", -5), ["subs #5", "b.vs"]);
    assert_eq!(path(ARM, "ssub_overflow", 5), ["subs #5", "b.vs"]);
    assert_eq!(path(ARM, "ssub_overflow", -5), ["adds #5", "b.vs"]);
    assert_eq!(path(ARM, "sadd_overflow", 1 << 40), ["adds", "b.vs"]);
    assert_eq!(path(X64, "sadd_overflow", 5), ["addq $0x5", "jo"]);
    assert_eq!(path(X64, "sadd_overflow", 1 << 40), ["addq", "jo"]);
}

#[test]
fn a_choice_whose_arm_is_a_checked_add_of_one_is_a_conditional_increment() {
    assert_eq!(selects(&machine_code(ARM, &chosen_against(1, SUM_ARM))), ["csinc"]);
    assert_eq!(selects(&machine_code(ARM, &chosen_against(2, SUM_ARM))), ["csel"]);
    assert_eq!(selects(&machine_code(ARM, &chosen_against(1, FLAG_ARM))), ["csel"]);
}

const INVARIANTS_READ_IN_A_LOOP: &str = "
function u0:0(i64, i64) -> i64 {
block0(v0: i64, v1: i64):
    v2 = imul v0, v0
    v3 = iconst.i64 129
    v4 = iadd v2, v3
    v5 = iconst.i64 0
    jump block1(v5, v5)

block1(v6: i64, v7: i64):
    v8 = iadd v4, v6
    v9 = iconst.i64 300
    v10 = isub v9, v6
    v11 = iadd v7, v8
    v12 = imul v11, v10
    v13 = iconst.i64 1
    v14 = iadd v6, v13
    v15 = icmp ult v14, v1
    brif v15, block1(v14, v12), block2

block2:
    v16 = iadd v4, v12
    return v16
}
";

fn optimized(text: &str) -> String {
    let func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").expect("opt_level is a Cranelift setting");
    let isa = cranelift_codegen::isa::lookup_by_name(ARM)
        .expect("the target's backend is built")
        .finish(settings::Flags::new(flags))
        .expect("the target's ISA builds");
    let mut ctx = Context::for_function(func);
    ctx.optimize(&*isa, &mut ControlPlane::default()).expect("the function optimizes");
    ctx.func.display().to_string()
}

fn read_on_both_sides_of_a_branch(values: usize, carried: bool) -> String {
    let held = |k: usize| if carried { 400 + k } else { 100 + k };
    let names = |first: usize| -> String { (0..values).map(|k| format!(", v{}", first + k)).collect() };
    let loads: String = (0..values).map(|k| format!("    v{} = load.i64 notrap aligned v0+{}\n", 100 + k, 8 * k)).collect();
    let params: String = match carried {
        true => (0..values).map(|k| format!(", v{}: i64", 400 + k)).collect(),
        false => String::new(),
    };
    let (passed, next, stepped) = match carried {
        true => (names(100), (0..values).map(|k| format!("    v{} = iadd v{}, v8\n", 500 + k, 400 + k)).collect(), names(500)),
        false => (String::new(), String::new(), String::new()),
    };
    let folded = |op: &str, first: usize| -> String {
        (0..values)
            .map(|k| {
                let into = if k == 0 { "v5".to_string() } else { format!("v{}", first + k - 1) };
                format!("    v{} = {op} {into}, v{}\n", first + k, held(k))
            })
            .collect()
    };
    format!(
        "
function u0:0(i64, i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
{loads}    v3 = iconst.i64 0
    jump block1(v3, v3{passed})

block1(v4: i64, v5: i64{params}):
    v6 = band v4, v2
    brif v6, block2, block3

block2:
{added}    jump block4(v{last_added})

block3:
{mixed}    jump block4(v{last_mixed})

block4(v7: i64):
    v8 = iconst.i64 1
    v9 = iadd v4, v8
{next}    v10 = icmp ult v9, v1
    brif v10, block1(v9, v7{stepped}), block5

block5:
    return v7
}}
",
        added = folded("iadd", 200),
        mixed = folded("bxor", 300),
        last_added = 200 + values - 1,
        last_mixed = 300 + values - 1,
    )
}

fn stack_stores_in_the_loop(code: &str) -> usize {
    code.lines()
        .skip_while(|line| !line.starts_with("block1:"))
        .take_while(|line| !line.starts_with("block6:"))
        .filter(|line| line.trim_start().starts_with("str ") && line.contains("[sp"))
        .count()
}

#[test]
fn a_value_reloaded_on_every_way_into_a_block_is_not_stored_back_and_one_the_loop_changes_is() {
    let unchanged = stack_stores_in_the_loop(&machine_code(ARM, &read_on_both_sides_of_a_branch(26, false)));
    let changed = stack_stores_in_the_loop(&machine_code(ARM, &read_on_both_sides_of_a_branch(23, true)));
    assert_eq!(unchanged, 0, "twenty-six values the loop only reads");
    assert_eq!(changed, 1, "twenty-three values the loop adds one to");
}

fn blocks_computing(text: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut block = "";
    for line in text.lines() {
        if line.starts_with("block") && line.ends_with(':') {
            block = line.split(['(', ':']).next().expect("a block line starts with its label");
        } else if wanted(line.trim()) && found.last().is_none_or(|last: &String| last != block) {
            found.push(block.to_string());
        }
    }
    found
}

#[test]
fn an_invariant_plus_a_constant_stays_above_the_loop_while_a_constant_is_copied_into_it() {
    let code = optimized(INVARIANTS_READ_IN_A_LOOP);
    let plus_129 = blocks_computing(&code, |line| line.contains("= iadd") && line.ends_with("= 129"));
    let three_hundred = blocks_computing(&code, |line| line.ends_with("= iconst.i64 300"));
    assert_eq!(plus_129, ["block0", "block2"], "the sum is copied below the loop and never into it");
    assert_eq!(three_hundred, ["block0", "block1"], "the constant is copied into the loop");
}

fn halves_packed_at(shift: u32) -> String {
    format!(
        "
function u0:0(i32, i32) -> i32 {{
block0(v0: i32, v1: i32):
    v2 = uextend.i64 v0
    v3 = uextend.i64 v1
    v4 = iconst.i64 {shift}
    v5 = ishl v3, v4
    v6 = bor v2, v5
    v7 = ireduce.i32 v6
    v8 = ushr v6, v4
    v9 = ireduce.i32 v8
    v10 = imul v7, v9
    return v10
}}
"
    )
}

fn packing(code: &str) -> usize {
    code.lines().filter(|line| ["= ishl", "= ushr", "= bor"].iter().any(|op| line.contains(op))).count()
}

#[test]
fn two_halves_packed_into_one_word_and_read_back_are_the_halves_unless_they_overlap() {
    assert_eq!(packing(&optimized(&halves_packed_at(32))), 0, "a high half shifted past the low one");
    assert_eq!(packing(&optimized(&halves_packed_at(31))), 4, "a high half shifted over the low one's top bit");
}

fn placed_twice_then_passed_on(second_use: &str) -> String {
    format!(
        "
function u0:0(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    brif v0, block1, block2

block1:
    v5 = iconst.i64 7
    v6 = iadd v0, v1
    v7 = imul v5, v6
    v9 = icmp ugt v7, v6
    brif v9, block3, block4

block2:
    v2 = iconst.i64 7
    v3 = iadd v0, v1
    v4 = imul v2, v3
    return v4

block3:
    jump block5({second_use})

block4:
    jump block5(v7)

block5(v8: i64):
    return v8
}}
"
    )
}

fn passed_from_its_own_block(text: &str) -> bool {
    use cranelift_codegen::ir::Block;
    let func = cranelift_reader::parse_functions(text).expect("the test's CLIF parses").remove(0);
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").expect("opt_level is a Cranelift setting");
    let isa = cranelift_codegen::isa::lookup_by_name(ARM)
        .expect("the target's backend is built")
        .finish(settings::Flags::new(flags))
        .expect("the target's ISA builds");
    let mut ctx = Context::for_function(func);
    ctx.optimize(&*isa, &mut ControlPlane::default()).expect("the function optimizes");
    let func = &ctx.func;
    let block3 = Block::from_u32(3);
    let jump = func.layout.last_inst(block3).expect("block3 ends in a jump");
    let passed = func.dfg.inst_values(jump).next().expect("the jump passes a value");
    let defined = func.dfg.value_def(passed).inst().and_then(|inst| func.layout.inst_block(inst));
    defined == Some(block3)
}

#[test]
fn a_constant_placed_in_two_sibling_blocks_is_made_again_where_a_block_below_the_second_passes_it_and_a_sum_is_not() {
    assert!(passed_from_its_own_block(&placed_twice_then_passed_on("v5")), "the constant is made again in the block that passes it");
    assert!(!passed_from_its_own_block(&placed_twice_then_passed_on("v6")), "a sum of two parameters is computed once and passed down");
}

use cranelift_codegen::ir::{ExternalName, FuncRef, Function};

use crate::{check_function, Bytes, Callee, Callees, Entry, Param};

pub struct AllCompiled;

impl Callees for AllCompiled {
    fn callee(&self, func: &Function, callee: FuncRef) -> Callee {
        match &func.dfg.ext_funcs[callee].name {
            ExternalName::TestCase(name) => Callee::Runtime(entry(&String::from_utf8_lossy(name.raw()))),
            _ => Callee::Compiled,
        }
    }
}

fn entry(name: &str) -> Option<Entry> {
    let params = match name {
        "acord_settle" => vec![Param::State, Param::Fills(Bytes::Fixed(16))],
        "acord_resume" => vec![Param::State, Param::Value, Param::Reads(Bytes::Whole), Param::Fills(Bytes::Fixed(16))],
        "acord_arr_release" => vec![Param::Array],
        "acord_arr_unshare8" => vec![Param::Unshares],
        _ => return None,
    };
    Some(Entry { params, vouches: None })
}

const ARM: &str = "aarch64";
const TARGETS: [&str; 1] = [ARM];

fn functions(text: &str) -> Vec<Function> {
    cranelift_reader::parse_functions(text).expect("the test's CLIF parses")
}

fn outcome(func: &Function) -> String {
    match check_function(func, &AllCompiled) {
        Ok(()) => "checks".to_string(),
        Err(refusal) => format!("{:?}", refusal.rule),
    }
}

fn outcomes(_target: &str, text: &str) -> Vec<String> {
    functions(text).iter().map(outcome).collect()
}

fn no_provenance(_target: &str) -> &'static str {
    "Unruled"
}

const LAYOUT: &str = "32 + 8 * len at 8 up to 0x0fff_ffff_ffff_fff0";

fn whole_array(start: i64, step: i64, back: &str) -> String {
    format!(
        "
function %total(i64 ! array_pointer({LAYOUT}, 0)) -> i64 {{
block0(v1: i64):
    v5 = load.i64 checked v1+8
    v8 = iconst.i64 0
    v7 = iconst.i64 {start}
    v9 = icmp sgt v5, v8
    brif v9, block1(v8, v7), block2(v8)

block1(v19: i64, v24: i64):
    v20 = iconst.i64 3
    v21 = ishl v24, v20
    v25 = iconst.i64 32
    v22 = iadd v1, v25
    v23 = iadd v22, v21
    v28 = load.i64 checked v23
    v29 = iadd v19, v28
    v26 = iconst.i64 {step}
    v30 = iadd v24, v26
    v31 = icmp {back} v30, v5
    brif v31, block1(v29, v30), block2(v29)

block2(v40: i64):
    return v40
}}
"
    )
}

#[test]
fn a_loop_up_to_its_arrays_own_length_reads_inside_it_and_one_element_more_does_not() {
    for target in TARGETS {
        let checked = |start: i64, step: i64, back: &str| outcomes(target, &whole_array(start, step, back));
        assert_eq!(checked(0, 1, "slt"), ["checks"], "on {target}");
        assert_eq!(checked(0, 1, "sle"), ["R12"], "a back edge running one further, on {target}");
        assert_eq!(checked(-1, 1, "slt"), ["R12"], "a counter entering at minus one, on {target}");
        assert_eq!(checked(0, 2, "slt"), ["checks"], "a step of two under a length never wraps, on {target}");
    }
}

fn versioned(precheck: &str) -> String {
    format!(
        "
function %part(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 {precheck}
    v7 = iadd v5, v6
    v14 = icmp sle v2, v7
    brif v14, block3, block4

block3:
    v96 = iconst.i64 0
    v97 = icmp sgt v2, v96
    brif v97, block6(v96, v96), block7(v96)

block6(v16: i64, v21: i64):
    v100 = iconst.i64 3
    v23 = ishl v21, v100
    v98 = iconst.i64 32
    v99 = iadd v1, v98
    v24 = iadd v99, v23
    v25 = load.i64 checked v24
    v26 = iadd v16, v25
    v101 = iconst.i64 1
    v40 = iadd v21, v101
    v41 = icmp slt v40, v2
    brif v41, block6(v26, v40), block7(v26)

block7(v74: i64):
    return v74

block4:
    v9 = iconst.i64 0
    return v9
}}
"
    )
}

#[test]
fn a_fast_copy_reads_inside_its_array_under_the_versioning_precheck_and_not_past_a_looser_one() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &versioned("0")), ["checks"], "n <= len, on {target}");
        assert_eq!(outcomes(target, &versioned("1")), ["R12"], "n <= len + 1, on {target}");
    }
}

fn row_read(slack: i64) -> String {
    format!(
        "
function %row(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 16
    v8 = iconst.i64 {slack}
    v9 = isub v5, v6
    v19 = iadd v9, v8
    v10 = icmp sle v2, v19
    v11 = iconst.i64 0
    v12 = icmp sge v2, v11
    v13 = band v10, v12
    brif v13, block1, block2

block1:
    v20 = iconst.i64 32
    v21 = iadd v1, v20
    v22 = iconst.i64 3
    v23 = ishl v2, v22
    v24 = iadd v21, v23
    jump block3(v11, v11)

block3(v31: i64, v32: i64):
    v33 = ishl v32, v22
    v34 = iadd v24, v33
    v35 = load.i64 checked v34
    v36 = iadd v31, v35
    v37 = iconst.i64 1
    v38 = iadd v32, v37
    v39 = icmp slt v38, v6
    brif v39, block3(v36, v38), block4(v36)

block4(v40: i64):
    return v40

block2:
    return v11
}}
"
    )
}

#[test]
fn a_row_read_by_a_counter_of_constant_bounds_stays_inside_its_precheck_and_not_past_a_looser_one() {
    assert_eq!(outcomes(ARM, &row_read(0)), ["checks"], "base + 16 <= len");
    assert_eq!(outcomes(ARM, &row_read(1)), ["R12"], "base + 16 <= len + 1");
}

fn read_at_a_mask_checked_before(mask: i64) -> String {
    format!(
        "
function %masked(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 3
    v7 = band v2, v6
    v8 = icmp slt v7, v5
    brif v8, block1, block2

block1:
    v9 = iconst.i64 {mask}
    v10 = band v2, v9
    v11 = iconst.i64 3
    v12 = ishl v10, v11
    v13 = iconst.i64 32
    v14 = iadd v1, v13
    v15 = iadd v14, v12
    v16 = load.i64 checked v15
    return v16

block2:
    v17 = iconst.i64 0
    return v17
}}
"
    )
}

#[test]
fn a_mask_checked_against_the_length_bounds_the_same_mask_computed_again_and_not_a_wider_one() {
    assert_eq!(outcomes(ARM, &read_at_a_mask_checked_before(3)), ["checks"], "x & 3 checked, x & 3 read");
    assert_eq!(outcomes(ARM, &read_at_a_mask_checked_before(7)), ["R12"], "x & 3 checked, x & 7 read");
}

fn row_read_counted_by(slack: i64) -> String {
    format!(
        "
function %row(i64 ! array_pointer({LAYOUT}, 0), i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v5 = load.i64 checked v1+8
    v11 = iconst.i64 0
    v6 = iconst.i64 1
    v7 = isub v3, v6
    v8, v9 = sadd_overflow v2, v7
    brif v9, block2, block5

block5:
    v18 = iconst.i64 {slack}
    v19 = iadd v5, v18
    v10 = icmp slt v8, v19
    v12 = icmp sge v2, v11
    v13 = band v10, v12
    brif v13, block1, block2

block1:
    v20 = iconst.i64 32
    v21 = iadd v1, v20
    v22 = iconst.i64 3
    v23 = ishl v2, v22
    v24 = iadd v21, v23
    jump block3(v11, v11)

block3(v31: i64, v32: i64):
    v39 = icmp slt v32, v3
    brif v39, block6, block4(v31)

block6:
    v33 = ishl v32, v22
    v34 = iadd v24, v33
    v35 = load.i64 checked v34
    v36 = iadd v31, v35
    v38 = iadd v32, v6
    jump block3(v36, v38)

block4(v40: i64):
    return v40

block2:
    return v11
}}
"
    )
}

#[test]
fn a_row_read_by_a_counter_bounded_by_a_register_stays_inside_its_precheck_and_not_past_a_looser_one() {
    assert_eq!(outcomes(ARM, &row_read_counted_by(0)), ["checks"], "base + count - 1 < len");
    assert_eq!(outcomes(ARM, &row_read_counted_by(1)), ["R12"], "base + count - 1 < len + 1");
}

fn first_element(contract: &str, guard: &str) -> String {
    format!(
        "
function %first(i64{contract}, i64) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp {guard} v5, v6
    brif v7, block1, block2

block1:
    v8 = load.i64 checked v1+32
    return v8

block2:
    return v2
}}
"
    )
}


#[test]
fn an_arrays_length_is_the_load_of_its_own_length_field_and_a_read_needs_a_guard_that_covers_it() {
    let contract = format!(" ! array_pointer({LAYOUT}, 0)");
    for target in TARGETS {
        let read = |contract: &str, guard: &str| outcomes(target, &first_element(contract, guard));
        assert_eq!(read(&contract, "sgt"), ["checks"], "the first element under len > 0, on {target}");
        assert_eq!(read(&contract, "sge"), ["R12"], "the first element under len >= 0, on {target}");
        assert_eq!(read("", "sgt"), [no_provenance(target)], "a pointer with no contract, on {target}");
    }
}

#[test]
fn an_array_pointer_is_a_contract_on_a_signature_and_never_a_claim_on_a_value() {
    let contract = format!("array_pointer({LAYOUT}, 0)");
    let length_of = |signature: &str, pointer: &str, load: &str| {
        format!(
            "
function %two({signature}) -> i64 {{
block0({pointer}: i64, v2: i64):
    {load} = load.i64 checked v1+8
    return v5
}}
"
        )
    };
    let declared = length_of(&format!("i64 ! {contract}, i64"), "v1", "v5");
    let claimed_on_a_parameter = length_of("i64, i64", &format!("v1 ! {contract}"), "v5");
    let claimed_on_a_load = length_of(&format!("i64 ! {contract}, i64"), "v1", &format!("v5 ! {contract}"));
    let stated_twice = length_of(&format!("i64 ! {contract}, i64"), "v1 ! range(64, 0, 0)", "v5");
    for target in TARGETS {
        assert_eq!(outcomes(target, &declared), ["checks"], "the contract on the signature, on {target}");
        assert_eq!(outcomes(target, &claimed_on_a_parameter), ["R5"], "a parameter claiming the contract, on {target}");
        assert_eq!(outcomes(target, &claimed_on_a_load), ["R5"], "a load claiming the contract, on {target}");
        assert_eq!(outcomes(target, &stated_twice), ["R5"], "a parameter stating a fact beside its signature's, on {target}");
    }
}

fn passed_round(next: &str) -> String {
    format!(
        "
function %walk(i64 ! array_pointer({LAYOUT}, 0)) -> i64 {{
block0(v0: i64):
    jump block1(v0)

block1(v1: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sgt v5, v6
    brif v7, block2, block3

block2:
    v8 = load.i64 checked v1+32
    jump block1({next})

block3:
    return v6
}}
"
    )
}

fn loaded_each_pass() -> String {
    format!(
        "
function %walk(i64 ! mem(mt0, 0, 0)) -> i64 {{
    mt0 = struct 8 {{ 0: i64 readonly ! array_pointer({LAYOUT}, 0) }}

block0(v0: i64):
    jump block1

block1:
    v1 = load.i64 checked v0
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sgt v5, v6
    brif v7, block2, block3

block2:
    v8 = load.i64 checked v1+32
    jump block1

block3:
    return v6
}}
"
    )
}

fn carried() -> String {
    format!(
        "
function %carry(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
block0(v0: i64, v2: i64):
    v3 = iconst.i64 0
    jump block1(v0, v3)

block1(v1: i64, v12: i64):
    v5 = load.i64 checked v1+8
    v14 = iconst.i64 3
    v16 = ishl v2, v14
    v18 = iconst.i64 32
    v17 = iadd v1, v18
    v15 = iadd v17, v16
    v7 = icmp ult v2, v5
    brif v7, block2, block3

block2:
    v13 = load.i64 checked v12
    jump block1(v1, v15)

block3:
    jump block1(v1, v15)
}}
"
    )
}

#[test]
fn an_arrays_pointer_can_be_loaded_or_passed_round_a_loop_unless_the_loop_carries_a_pointer_into_it() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &loaded_each_pass()), ["checks"], "a pointer loaded from its cell on each pass, on {target}");
        assert_eq!(outcomes(target, &passed_round("v1")), ["checks"], "a pointer passed on each pass, on {target}");
        assert_eq!(outcomes(target, &passed_round("v8")), [no_provenance(target)], "an element passed as the next pointer, on {target}");
        assert_eq!(outcomes(target, &carried()), ["Unruled"], "a read through the last pass's pointer, which may be null, on {target}");
    }
}

fn added(pointer: &str) -> String {
    format!(
        "
function %added(i64 ! {pointer}, i64 ! range(64, 0, 0)) -> i64 {{
    mt0 = struct 8 {{ 0: i64 }}

block0(v0: i64, v1: i64):
    v2 ! mem(mt0, 0, 0) = iadd v0, v1
    v3 = load.i64 checked v2
    return v3
}}
"
    )
}

fn passed_on(from: &str, to: &str) -> String {
    format!(
        "
function %passed(i64 ! {from}, i64 ! {from}, i64) -> i64 {{
    mt0 = struct 8 {{ 0: i64 }}

block0(v0: i64, v5: i64, v6: i64):
    brif v6, block1, block2

block1:
    jump block3(v0)

block2:
    jump block3(v5)

block3(v1 ! {to}: i64):
    return v1
}}
"
    )
}

#[test]
fn a_pointer_that_may_be_null_never_passes_for_one_that_cannot() {
    let (sure, maybe) = ("mem(mt0, 0, 0)", "mem(mt0, 0, 0, nullable)");
    for target in TARGETS {
        assert_eq!(outcomes(target, &added(sure)), ["checks"], "a pointer plus zero, on {target}");
        assert_eq!(outcomes(target, &added(maybe)), ["R5"], "a maybe-null pointer plus zero claimed never null, on {target}");
        assert_eq!(outcomes(target, &passed_on(sure, maybe)), ["checks"], "a pointer where null is allowed, on {target}");
        assert_eq!(outcomes(target, &passed_on(maybe, sure)), ["R11"], "a maybe-null pointer where it is not, on {target}");
    }
}

fn two_arrays(second_bound: &str) -> String {
    format!(
        "
function %dot(i64 ! array_pointer({LAYOUT}, 0), i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v7 = load.i64 checked v1+8
    v10 = load.i64 checked v2+8
    v18 = icmp sle v3, v7
    v21 = icmp sle v3, {second_bound}
    v22 = band v18, v21
    brif v22, block3, block4

block3:
    v92 = iconst.i64 0
    v93 = icmp sgt v3, v92
    brif v93, block6(v92, v92), block7(v92)

block6(v24: i64, v29: i64):
    v30 = iconst.i64 3
    v31 = ishl v29, v30
    v32 = iconst.i64 32
    v33 = iadd v1, v32
    v34 = iadd v33, v31
    v35 = load.i64 checked v34
    v36 = iadd v2, v32
    v37 = iadd v36, v31
    v38 = load.i64 checked v37
    v39 = imul v35, v38
    v40 = iadd v24, v39
    v41 = iconst.i64 1
    v42 = iadd v29, v41
    v43 = icmp slt v42, v3
    brif v43, block6(v40, v42), block7(v40)

block7(v74: i64):
    return v74

block4:
    v9 = iconst.i64 0
    return v9
}}
"
    )
}

#[test]
fn a_fast_copy_over_two_arrays_reads_both_under_both_prechecks_and_not_under_the_first_alone() {
    assert_eq!(outcomes(ARM, &two_arrays("v10")), ["checks"], "both arrays' lengths prechecked");
    assert_eq!(outcomes(ARM, &two_arrays("v7")), ["R12"], "the first array's length prechecked twice");
}

fn guarded_read(stride: u32, size: u32, low: i64, past: i64, offset: i64) -> String {
    let ty = format!("i{}", size * 8);
    let shift = stride.trailing_zeros();
    format!(
        "
function %read(i64 ! array_pointer(32 + {stride} * len at 8 up to 0x0fff_ffff_ffff_fff0, 0), i64) -> {ty} {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v3 = iconst.i64 {low}
    v6 = icmp sge v2, v3
    brif v6, block1, block3

block1:
    v4 = iconst.i64 {past}
    v7 = iadd v5, v4
    v8 = icmp sle v2, v7
    brif v8, block2, block3

block2:
    v20 = iconst.i64 {shift}
    v9 = ishl v2, v20
    v21 = iconst.i64 {offset}
    v10 = iadd v1, v21
    v11 = iadd v10, v9
    v12 = load.{ty} checked v11
    return v12

block3:
    v13 = iconst.{ty} 0
    return v13
}}
"
    )
}

#[test]
fn a_guarded_read_checks_exactly_when_every_index_the_guards_allow_lands_in_the_payload() {
    const HEADER: i64 = 32;
    let mut wrong = Vec::new();
    for target in TARGETS {
        for stride in [1u32, 2, 4, 8] {
            for size in [1u32, 2, 4, 8] {
                for low in -1..=1 {
                    for past in -2..=1 {
                        for offset in HEADER - 8..=HEADER + 8 {
                            let stride_i = i64::from(stride);
                            let inside = stride_i * low + offset >= HEADER
                                && stride_i * past + offset + i64::from(size) <= HEADER;
                            let wanted = if inside { "checks" } else { "R12" };
                            let text = guarded_read(stride, size, low, past, offset);
                            let got: Vec<String> = functions(&text).iter().map(outcome).collect();
                            if got != [wanted] {
                                wrong.push((target, stride, size, low, past, offset, got));
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(wrong.first(), None, "{} of the reads differ from brute force", wrong.len());
}

fn calling(argument: &str, callee_param: &str) -> String {
    format!(
        "
function %caller(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64 {{
    sig0 = (i64{callee_param}) -> i64
    fn0 = u0:1 sig0

block0(v0: i64, v1: i64):
    v2 = iconst.i64 32
    v3 = iadd v0, v2
    v4 = call fn0({argument})
    return v4
}}
"
    )
}

#[test]
fn a_call_owes_each_argument_the_contract_its_signature_declares() {
    let owed = format!(" ! array_pointer({LAYOUT}, 0)");
    for target in TARGETS {
        assert_eq!(outcomes(target, &calling("v0", &owed)), ["checks"], "the header pointer, on {target}");
        assert_eq!(outcomes(target, &calling("v3", &owed)), ["R20"], "a pointer into the payload, on {target}");
        assert_eq!(outcomes(target, &calling("v1", &owed)), ["R20"], "a value with no contract, on {target}");
        assert_eq!(outcomes(target, &calling("v1", "")), ["checks"], "a signature owing nothing, on {target}");
    }
}

fn returning(returned: &str, promised: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64) -> i64{promised} {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 32
    v3 = iadd v0, v2
    return {returned}
}}
"
    )
}

#[test]
fn a_return_owes_the_contract_its_signature_promises() {
    let promised = format!(" ! array_pointer({LAYOUT}, 0)");
    for target in TARGETS {
        assert_eq!(outcomes(target, &returning("v0", &promised)), ["checks"], "the header pointer, on {target}");
        assert_eq!(outcomes(target, &returning("v3", &promised)), ["R21"], "a pointer into the payload, on {target}");
        assert_eq!(outcomes(target, &returning("v1", &promised)), ["R21"], "a value with no contract, on {target}");
        assert_eq!(outcomes(target, &returning("v1", "")), ["checks"], "a signature promising nothing, on {target}");
    }
}

fn from_a_call(promised: &str) -> String {
    format!(
        "
function %f() -> i64 {{
    sig0 = () -> i64{promised}
    fn0 = u0:1 sig0

block0:
    v1 = call fn0()
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sgt v5, v6
    brif v7, block1, block2

block1:
    v8 = load.i64 checked v1+32
    return v8

block2:
    return v6
}}
"
    )
}

#[test]
fn a_calls_result_starts_an_array_when_its_signature_promises_one() {
    let promised = format!(" ! array_pointer({LAYOUT}, 0)");
    for target in TARGETS {
        assert_eq!(outcomes(target, &from_a_call(&promised)), ["checks"], "on {target}");
        assert_eq!(outcomes(target, &from_a_call("")), [no_provenance(target)], "a result promised nothing, on {target}");
    }
}

#[test]
fn a_block_no_length_can_reach_needs_no_proof_and_one_a_zero_length_reaches_does() {
    let contract = format!(" ! array_pointer({LAYOUT}, 0)");
    for target in TARGETS {
        let read = |guard: &str| outcomes(target, &first_element(&contract, guard));
        assert_eq!(read("slt"), ["checks"], "no length is below zero, on {target}");
        assert_eq!(read("sle"), ["R12"], "a zero length holds no first element, on {target}");
    }
}

const LAYOUT_WITH_CAPACITY: &str = "32 + 8 * len at 8 cap at 16 up to 0x0fff_ffff_ffff_fff0";

fn after_a_length_store(layout: &str, added: &str, guarded: bool) -> String {
    let guard = match guarded {
        true => "v14 = load.i64 checked v1+16\n    v15 = icmp sle v7, v14\n    brif v15, block1, block2",
        false => "jump block1",
    };
    format!(
        "
function %f(i64 ! array_pointer({layout}, 0)) -> i64 {{
block0(v1: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 {added}
    v7 = iadd v5, v6
    {guard}

block1:
    store v7, v1+8
    v8 = iconst.i64 3
    v9 = ishl v5, v8
    v10 = iconst.i64 32
    v11 = iadd v1, v10
    v12 = iadd v11, v9
    v13 = load.i64 checked v12
    return v13

block2:
    return v5
}}
"
    )
}

#[test]
fn a_store_to_the_length_field_within_the_capacity_sets_the_length_later_reads_are_held_to_and_one_the_capacity_does_not_bound_is_refused() {
    for target in TARGETS {
        let stored = |layout: &str, added: &str, guarded: bool| outcomes(target, &after_a_length_store(layout, added, guarded));
        assert_eq!(stored(LAYOUT_WITH_CAPACITY, "1", true), ["checks"], "one longer within the capacity, so the old length indexes the last element, on {target}");
        assert_eq!(stored(LAYOUT_WITH_CAPACITY, "0", true), ["R12"], "unchanged, so the old length is one past the end, on {target}");
        assert_eq!(stored(LAYOUT_WITH_CAPACITY, "1", false), ["R13"], "one longer with the capacity unread, on {target}");
        assert_eq!(stored(LAYOUT, "1", true), ["R13"], "a layout without a capacity field holds a length to nothing, on {target}");
    }
}

fn pushed_in_place(room: &str, length_first: bool) -> String {
    let stores = match length_first {
        true => "store v9, v1+8\n    store.i64 checked v2, v14",
        false => "store.i64 checked v2, v14\n    store v9, v1+8",
    };
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT_WITH_CAPACITY}, 0), i64) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = load.i64 checked v1+16
    v7 = icmp {room} v5, v6
    brif v7, block1, block2

block1:
    v8 = iconst.i64 1
    v9 = iadd v5, v8
    v10 = iconst.i64 3
    v11 = ishl v5, v10
    v12 = iconst.i64 32
    v13 = iadd v1, v12
    v14 = iadd v13, v11
    {stores}
    return v9

block2:
    return v5
}}
"
    )
}

#[test]
fn a_push_stores_the_length_within_the_capacity_and_then_the_element_at_the_old_length_and_not_the_other_way_round() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &pushed_in_place("ult", true)), ["checks"], "the length below the capacity, on {target}");
        assert_eq!(outcomes(target, &pushed_in_place("ult", false)), ["checks"], "the element below the capacity and then the length, a window in the other order, on {target}");
        assert_eq!(outcomes(target, &pushed_in_place("ule", true)), ["R13"], "a length that may reach the capacity, on {target}");
    }
}

fn grown_by_a_call(contract: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT_WITH_CAPACITY}, 0)) -> i64 {{
    sig0 = (i64) -> i64 ! array_pointer({LAYOUT_WITH_CAPACITY}, 0, {contract})
    fn0 = u0:1 sig0

block0(v1: i64):
    v2 = call fn0(v1)
    v5 = load.i64 checked v2+8
    v8 = iconst.i64 1
    v9 = iadd v5, v8
    store v9, v2+8
    return v9
}}
"
    )
}

fn read_at_a_parameter_within_its_range(most: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64 ! dynamic_range(64, 0x0, {most})) -> i64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 10
    v7 = icmp sge v5, v6
    brif v7, block1, block2

block1:
    v8 = iconst.i64 3
    v9 = ishl v2, v8
    v10 = iconst.i64 32
    v11 = iadd v1, v10
    v12 = iadd v11, v9
    v13 = load.i64 checked v12
    return v13

block2:
    return v6
}}
"
    )
}

#[test]
fn a_parameter_within_the_range_its_signature_states_reads_inside_an_array_at_least_that_long_and_one_reaching_the_length_does_not() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &read_at_a_parameter_within_its_range("0x9")), ["checks"], "a parameter at most nine reads below a length of at least ten, on {target}");
        assert_eq!(outcomes(target, &read_at_a_parameter_within_its_range("0xa")), ["R12"], "a parameter at most ten may reach the length, on {target}");
    }
}

fn calling_with_a_bounded_argument(guarded: bool) -> String {
    let guard = match guarded {
        true => "v6 = iconst.i64 9\n    v7 = icmp sle v2, v6\n    v8 = iconst.i64 0\n    v9 = icmp sge v2, v8\n    v10 = band v7, v9\n    brif v10, block1, block2",
        false => "jump block1",
    };
    format!(
        "
function %g(i64) -> i64 {{
    sig0 = (i64 ! dynamic_range(64, 0x0, 0x9)) -> i64
    fn0 = u0:1 sig0

block0(v2: i64):
    {guard}

block1:
    v11 = call fn0(v2)
    return v11

block2:
    v12 = iconst.i64 0
    return v12
}}
"
    )
}

#[test]
fn a_call_meets_a_parameters_range_when_the_argument_is_shown_within_it_and_not_otherwise() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &calling_with_a_bounded_argument(true)), ["checks"], "an argument shown within the range, on {target}");
        assert_eq!(outcomes(target, &calling_with_a_bounded_argument(false)), ["R20"], "an argument of any value, on {target}");
    }
}

#[test]
fn a_call_promising_room_lets_the_length_grow_by_one_and_one_promising_the_length_alone_does_not() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &grown_by_a_call("counted like 0 with room")), ["checks"], "on {target}");
        assert_eq!(outcomes(target, &grown_by_a_call("counted like 0")), ["R13"], "the capacity unknown, on {target}");
    }
}

fn float_counted(entry: &str, back: &str) -> String {
    format!(
        "
function %total(i64 ! array_pointer({LAYOUT}, 0)) -> f64 {{
block0(v1: i64):
    v5 = load.i64 checked v1+8
    v6 = fcvt_from_sint.f64 v5
    v7 = f64const 0.0
    v8 = fcmp {entry} v7, v6
    brif v8, block1(v7, v7), block2(v7)

block1(v19: f64, v24: f64):
    v20 = fcvt_to_sint_sat.i64 v24
    v21 = iconst.i64 3
    v22 = ishl v20, v21
    v25 = iconst.i64 32
    v23 = iadd v1, v25
    v26 = iadd v23, v22
    v28 = load.f64 checked v26
    v29 = fadd v19, v28
    v27 = f64const 0x1.0p0
    v30 = fadd v24, v27
    v31 = fcmp {back} v30, v6
    brif v31, block1(v29, v30), block2(v29)

block2(v40: f64):
    return v40
}}
"
    )
}

fn reach_checked_once(base_guard: &str, reach: &str, cc: &str, certified: bool) -> String {
    let most = match certified {
        true => "v10, v15 = sadd_overflow v2, {reach}\n    v18 = iconst.i8 1\n    v16 = bxor v15, v18",
        false => "v10 = iadd v2, {reach}\n    v16 = iconst.i8 1",
    }
    .replace("{reach}", reach);
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp {base_guard} v2, v6
    v8 = iconst.i64 -1
    v9 = iadd v3, v8
    {most}
    v11 = icmp {cc} v10, v5
    v12 = band v7, v11
    v17 = band v12, v16
    v13 = icmp sgt v3, v6
    v14 = band v17, v13
    brif v14, block3, block2(v6)

block3:
    jump block1(v6, v6)

block1(v19: i64, v24: i64):
    v20 = iadd v2, v24
    v21 = iconst.i64 3
    v22 = ishl v20, v21
    v25 = iconst.i64 32
    v23 = iadd v1, v25
    v26 = iadd v23, v22
    v28 = load.i64 checked v26
    v29 = iadd v19, v28
    v27 = iconst.i64 1
    v30 = iadd v24, v27
    v31 = icmp slt v30, v3
    brif v31, block1(v29, v30), block2(v29)

block2(v40: i64):
    return v40
}}
"
    )
}

#[test]
fn a_read_at_a_steady_base_plus_the_counter_is_inside_under_a_once_check_of_the_last_reach_and_not_one_short_of_it() {
    let checked = |base_guard: &str, reach: &str, cc: &str, certified: bool| outcomes(ARM, &reach_checked_once(base_guard, reach, cc, certified));
    assert_eq!(checked("sge", "v9", "slt", true), ["checks"], "the base plus the last counter below the length");
    assert_eq!(checked("sge", "v3", "sle", true), ["checks"], "the base plus the count at most the length");
    assert_eq!(checked("sge", "v9", "sle", true), ["R12"], "the base plus the last counter at most the length, one past");
    assert_eq!(checked("sle", "v9", "slt", true), ["R12"], "a base at most zero may fall before the header");
    assert_eq!(checked("sge", "v9", "slt", false), ["R12"], "a reach no overflow flag certifies may have wrapped");
}

fn strided_reach_checked_once(stride_guard: &str, certified: bool) -> String {
    let reach = match certified {
        true => "v11 = imul v10, v4\n    v12 = smulhi v10, v4\n    v44 = iconst.i64 63\n    v13 = sshr v11, v44\n    v14 = icmp eq v12, v13",
        false => "v11 = imul v10, v4\n    v14 = iconst.i8 1",
    };
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64, v4: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sge v2, v6
    v8 = icmp {stride_guard} v4, v6
    v9 = iconst.i64 -1
    v10 = iadd v3, v9
    {reach}
    v15, v16 = sadd_overflow v2, v11
    v17 = iconst.i8 1
    v18 = bxor v16, v17
    v19 = icmp slt v15, v5
    v20 = band v7, v8
    v21 = band v20, v14
    v22 = band v21, v18
    v23 = band v22, v19
    v24 = icmp sgt v3, v6
    v25 = band v23, v24
    brif v25, block3, block2(v6)

block3:
    jump block1(v6, v6)

block1(v30: i64, v31: i64):
    v32 = imul v31, v4
    v33 = iadd v2, v32
    v34 = iconst.i64 3
    v35 = ishl v33, v34
    v36 = iconst.i64 32
    v37 = iadd v1, v36
    v38 = iadd v37, v35
    v39 = load.i64 checked v38
    v40 = iadd v30, v39
    v41 = iconst.i64 1
    v42 = iadd v31, v41
    v43 = icmp slt v42, v3
    brif v43, block1(v40, v42), block2(v40)

block2(v50: i64):
    return v50
}}
"
    )
}

#[test]
fn a_read_at_a_steady_base_plus_the_counter_times_a_stride_is_inside_under_a_once_check_of_the_last_reach() {
    let checked = |stride_guard: &str, certified: bool| outcomes(ARM, &strided_reach_checked_once(stride_guard, certified));
    assert_eq!(checked("sge", true), ["checks"], "a stride at least zero under a certified last reach");
    assert_eq!(checked("sge", false), ["R12"], "a last reach no high half certifies may have wrapped");
    assert_eq!(checked("sle", true), ["R12"], "a stride at most zero reaches below the base");
}

fn at_the_lesser(first_guard: &str, second_guard: &str, length_guard: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp {first_guard} v2, v6
    v8 = icmp {second_guard} v3, v6
    v9 = icmp {length_guard} v2, v5
    v10 = band v7, v8
    v11 = band v10, v9
    brif v11, block1, block2

block1:
    v12 = icmp slt v2, v3
    v13 = select v12, v2, v3
    v14 = iconst.i64 3
    v15 = ishl v13, v14
    v16 = iconst.i64 32
    v17 = iadd v1, v16
    v18 = iadd v17, v15
    v19 = load.i64 checked v18
    return v19

block2:
    return v6
}}
"
    )
}

#[test]
fn a_select_of_the_lesser_of_two_is_at_most_either_and_at_least_the_lesser_of_their_floors() {
    assert_eq!(outcomes(ARM, &at_the_lesser("sge", "sge", "slt")), ["checks"], "both at least zero, the first below the length");
    assert_eq!(outcomes(ARM, &at_the_lesser("sge", "sgt", "sle")), ["R12"], "the first at most the length, so the lesser may be the length");
    assert_eq!(outcomes(ARM, &at_the_lesser("sge", "sle", "slt")), ["R12"], "the second at most zero, so the lesser may fall below the header");
}

#[test]
fn a_float_counter_under_a_float_bound_reads_inside_its_array_and_one_reaching_the_bound_does_not() {
    assert_eq!(outcomes(ARM, &float_counted("lt", "lt")), ["checks"]);
    assert_eq!(outcomes(ARM, &float_counted("lt", "le")), ["R12"], "a back edge reaching the length");
    assert_eq!(outcomes(ARM, &float_counted("le", "lt")), ["R12"], "an entry at a zero length");
}

fn float_counted_from_a_parameter(whole: bool, back: &str, cc: &str) -> String {
    let first_whole = match whole {
        true => "v11 = fcmp eq v10, v3",
        false => "v11 = iconst.i8 1",
    };
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), f64, f64, f64) -> f64 {{
block0(v1: i64, v2: f64, v3: f64, v4: f64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = fcvt_to_sint_sat.i64 v2
    v8 = fcvt_to_sint_sat.i64 v3
    v9 = fcvt_to_sint_sat.i64 v4
    v10 = fcvt_from_sint.f64 v8
    {first_whole}
    v12 = fcvt_from_sint.f64 v9
    v13 = fcmp eq v12, v4
    v14 = fcvt_from_sint.f64 v7
    v15 = fcmp eq v14, v2
    v16, v17 = sadd_overflow v7, v8
    v18 = iconst.i8 1
    v19 = bxor v17, v18
    v20 = icmp sge v16, v6
    v21 = iconst.i64 -1
    v22 = iadd v9, v21
    v23, v24 = sadd_overflow v7, v22
    v25 = bxor v24, v18
    v26 = icmp {cc} v23, v5
    v27 = icmp sge v9, v6
    v28 = band v11, v13
    v29 = band v28, v15
    v30 = band v29, v19
    v31 = band v30, v20
    v32 = band v31, v25
    v33 = band v32, v26
    v34 = band v33, v27
    v35 = f64const 0.0
    brif v34, block3, block2(v35)

block3:
    v36 = fcmp lt v3, v4
    brif v36, block1(v35, v3), block2(v35)

block1(v41: f64, v42: f64):
    v43 = fcvt_to_sint_sat.i64 v42
    v44 = iadd v7, v43
    v45 = iconst.i64 3
    v46 = ishl v44, v45
    v47 = iconst.i64 32
    v48 = iadd v1, v47
    v49 = iadd v48, v46
    v50 = load.f64 checked v49
    v51 = fadd v41, v50
    v52 = f64const 0x1.0p0
    v53 = fadd v42, v52
    v54 = fcmp {back} v53, v4
    brif v54, block1(v51, v53), block2(v51)

block2(v60: f64):
    return v60
}}
"
    )
}

#[test]
fn a_float_counter_from_a_whole_parameter_reads_at_a_base_plus_its_conversion_under_a_once_check_and_not_from_a_parameter_unshown_whole() {
    let checked = |whole: bool, back: &str, cc: &str| outcomes(ARM, &float_counted_from_a_parameter(whole, back, cc));
    assert_eq!(checked(true, "lt", "slt"), ["checks"], "the counter starts at a whole parameter under a whole bound");
    assert_eq!(checked(false, "lt", "slt"), ["R12"], "a start not shown whole may be a fraction below the bound");
    assert_eq!(checked(true, "le", "slt"), ["R12"], "a back edge reaching the bound");
    assert_eq!(checked(true, "lt", "sle"), ["R12"], "the base plus the last counter at most the length, one past");
}

fn read_at_a_base_under_a_float_guard(entry: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64, f64) -> f64 {{
block0(v1: i64, v2: i64, v3: i64, v4: f64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sge v2, v6
    v8 = icmp sge v3, v6
    v9 = fcvt_to_sint_sat.i64 v4
    v10 = fcvt_from_sint.f64 v9
    v11 = fcmp eq v10, v4
    v12 = iconst.i64 -1
    v13 = iadd v9, v12
    v14 = imul v13, v3
    v15 = smulhi v13, v3
    v16 = iconst.i64 63
    v17 = sshr v14, v16
    v18 = icmp eq v15, v17
    v19, v20 = sadd_overflow v2, v14
    v21 = iconst.i8 1
    v22 = bxor v20, v21
    v23 = icmp slt v19, v5
    v24 = band v7, v8
    v25 = band v24, v11
    v26 = band v25, v18
    v27 = band v26, v22
    v28 = band v27, v23
    v29 = f64const 0.0
    brif v28, block3, block2(v29)

block3:
    v30 = fcmp {entry} v29, v4
    brif v30, block1(v29, v29), block2(v29)

block1(v41: f64, v42: f64):
    v43 = iconst.i64 3
    v44 = ishl v2, v43
    v45 = iconst.i64 32
    v46 = iadd v1, v45
    v47 = iadd v46, v44
    v48 = load.f64 checked v47
    v49 = fadd v41, v48
    v50 = f64const 0x1.0p0
    v51 = fadd v42, v50
    v52 = fcmp lt v51, v4
    brif v52, block1(v49, v51), block2(v49)

block2(v60: f64):
    return v60
}}
"
    )
}

#[test]
fn a_float_guard_on_the_count_reaches_the_base_through_the_last_reach_it_bounds_and_a_guard_admitting_zero_does_not() {
    assert_eq!(outcomes(ARM, &read_at_a_base_under_a_float_guard("lt")), ["checks"], "a count above zero makes the last reach at least zero");
    assert_eq!(outcomes(ARM, &read_at_a_base_under_a_float_guard("le")), ["R12"], "a count of zero puts the last reach a stride below the base");
}

fn read_before_a_float_ordered_index(bounded: bool, cc: &str) -> String {
    let within = match bounded {
        true => "v9 = icmp sle v2, v8",
        false => "v9 = iconst.i8 1",
    };
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64) -> f64 {{
block0(v1: i64, v2: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 1
    v7 = icmp sge v2, v6
    v8 = iconst.i64 0x20_0000_0000_0000
    {within}
    v10 = fcvt_from_sint.f64 v2
    v11 = fcvt_from_sint.f64 v5
    v12 = fcmp {cc} v10, v11
    v13 = band v7, v9
    v14 = band v13, v12
    v15 = f64const 0.0
    brif v14, block1, block2(v15)

block1:
    v16 = iconst.i64 -1
    v17 = iadd v2, v16
    v18 = iconst.i64 3
    v19 = ishl v17, v18
    v20 = iconst.i64 32
    v21 = iadd v1, v20
    v22 = iadd v21, v19
    v23 = load.f64 checked v22
    jump block2(v23)

block2(v30: f64):
    return v30
}}
"
    )
}

#[test]
fn an_index_at_most_the_length_as_floats_is_at_most_the_length_only_below_two_to_the_fifty_three_and_below_it_as_floats_is_below_it_regardless() {
    let checked = |bounded: bool, cc: &str| outcomes(ARM, &read_before_a_float_ordered_index(bounded, cc));
    assert_eq!(checked(true, "le"), ["checks"], "an index at most two to the fifty-three converts exactly");
    assert_eq!(checked(false, "le"), ["R12"], "an index past two to the fifty-three may round down onto the length");
    assert_eq!(checked(false, "lt"), ["checks"], "an index below the length as floats is below it");
}

fn read_at_a_base_plus_a_remainder(rem: &str, d: i64, lowest: i64, highest: i64, dividend_guarded: bool) -> String {
    let guard = match dividend_guarded {
        true => "v30 = icmp sge v3, v11\n    v31 = band v20, v30\n    brif v31, block1, block2(v11)",
        false => "brif v20, block1, block2(v11)",
    };
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 {lowest}
    v7, v8 = sadd_overflow v2, v6
    v9 = iconst.i8 1
    v10 = bxor v8, v9
    v11 = iconst.i64 0
    v12 = icmp sge v7, v11
    v13 = iconst.i64 {highest}
    v14, v15 = sadd_overflow v2, v13
    v16 = bxor v15, v9
    v17 = icmp slt v14, v5
    v18 = band v10, v12
    v19 = band v18, v16
    v20 = band v19, v17
    {guard}

block1:
    v21 = iconst.i64 {d}
    v22 = {rem} v3, v21
    v23 = iadd v2, v22
    v24 = iconst.i64 3
    v25 = ishl v23, v24
    v26 = iconst.i64 32
    v27 = iadd v1, v26
    v28 = iadd v27, v25
    v29 = load.i64 checked v28
    jump block2(v29)

block2(v40: i64):
    return v40
}}
"
    )
}

fn write_at_a_base_plus_the_counter_checked_once(cc: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer({LAYOUT}, 0), i64, i64) -> i64 {{
block0(v1: i64, v2: i64, v3: i64):
    v5 = load.i64 checked v1+8
    v6 = iconst.i64 0
    v7 = icmp sge v2, v6
    v8 = iconst.i64 -1
    v9 = iadd v3, v8
    v10, v15 = sadd_overflow v2, v9
    v18 = iconst.i8 1
    v16 = bxor v15, v18
    v11 = icmp {cc} v10, v5
    v12 = band v7, v11
    v17 = band v12, v16
    v13 = icmp sgt v3, v6
    v14 = band v17, v13
    brif v14, block3, block2(v6)

block3:
    jump block1(v6, v6)

block1(v19: i64, v24: i64):
    v20 = iadd v2, v24
    v21 = iconst.i64 3
    v22 = ishl v20, v21
    v25 = iconst.i64 32
    v23 = iadd v1, v25
    v26 = iadd v23, v22
    store.i64 checked v19, v26
    v29 = iadd v19, v24
    v27 = iconst.i64 1
    v30 = iadd v24, v27
    v31 = icmp slt v30, v3
    brif v31, block1(v29, v30), block2(v29)

block2(v40: i64):
    return v40
}}
"
    )
}

#[test]
fn a_write_at_a_steady_base_plus_the_counter_is_inside_under_a_once_check_of_the_last_reach_and_not_one_past_it() {
    assert_eq!(outcomes(ARM, &write_at_a_base_plus_the_counter_checked_once("slt")), ["checks"], "the base plus the last counter below the length");
    assert_eq!(outcomes(ARM, &write_at_a_base_plus_the_counter_checked_once("sle")), ["R12"], "the base plus the last counter at most the length, one past");
}

fn stores_into_a_counted_result(count: i64, place: i64) -> String {
    let offset = 32 + 8 * place;
    format!(
        "
function %f() -> i64 {{
    sig0 = (i64) -> i64 ! array_pointer({LAYOUT}, 0, counted 0)
    fn0 = u0:1 sig0

block0:
    v1 = iconst.i64 {count}
    v2 = call fn0(v1)
    v3 = iconst.i64 7
    store.i64 checked v3, v2+{offset}
    return v2
}}
"
    )
}

#[test]
fn a_store_at_a_constant_place_into_a_result_counted_by_the_argument_is_inside_below_the_count_and_not_at_it() {
    for target in TARGETS {
        assert_eq!(outcomes(target, &stores_into_a_counted_result(3, 2)), ["checks"], "the last place of three, on {target}");
        assert_eq!(outcomes(target, &stores_into_a_counted_result(3, 3)), ["R12"], "the place past three, on {target}");
    }
}

#[test]
fn a_read_at_a_base_plus_a_remainder_by_a_literal_is_inside_under_a_once_check_spanning_the_remainders_and_not_one_short_of_them() {
    let level = "none";
    let checked = |rem: &str, d: i64, lowest: i64, highest: i64, guarded: bool| outcomes(level, &read_at_a_base_plus_a_remainder(rem, d, lowest, highest, guarded));
    assert_eq!(checked("urem", 8, 0, 7, false), ["checks"], "an unsigned remainder by eight spans up to seven, at {level}");
    assert_eq!(checked("urem", 8, 0, 6, false), ["R12"], "a span one short of seven, at {level}");
    assert_eq!(checked("urem", 7, 0, 6, false), ["checks"], "an unsigned remainder by seven spans up to six, at {level}");
    assert_eq!(checked("urem", 7, 0, 5, false), ["R12"], "a span one short of six, at {level}");
    assert_eq!(checked("srem", 8, -7, 7, false), ["checks"], "a signed remainder by eight spans both ways, at {level}");
    assert_eq!(checked("srem", 8, 0, 7, false), ["R12"], "a signed remainder of a dividend of either sign may fall below the base, at {level}");
    assert_eq!(checked("srem", 8, 0, 7, true), ["checks"], "a signed remainder of a dividend at least zero is at least zero, at {level}");
    assert_eq!(checked("srem", 7, -6, 6, false), ["checks"], "a signed remainder by seven spans both ways, at {level}");
    assert_eq!(checked("srem", 7, 0, 6, true), ["checks"], "a signed remainder by seven of a dividend at least zero is at least zero, at {level}");
    assert_eq!(checked("srem", 7, 0, 6, false), ["R12"], "a signed remainder by seven of a dividend of either sign may fall below the base, at {level}");
}

#[test]
fn zz_debug() {
    for text in [reach_checked_once("sge", "v9", "slt", true)] {
        for func in functions(&text) {
            println!("{:?}", check_function(&func, &AllCompiled));
        }
    }
}

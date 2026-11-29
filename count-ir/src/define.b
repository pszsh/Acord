```rust
fn accepted(text: &str) -> Result<(), String> {
    crate::__sapling::accepted(text)
}

fn resumed(stored: &str) -> String {
    format!(
        "
function %f(i64 ! mem(mt0, 0, 0)) -> i64 {{
    ss0 = explicit_slot 16, align = 16
    ss1 = explicit_slot 16, align = 16
    mt0 = struct 8 {{ 0: i64 }}
    sig0 = (i64, i64, i64, i64) -> i64
    fn0 = %acord_resume sig0
block0(v0: i64):
    v1 = iconst.i64 0
    {stored}
    v4 = stack_addr.i64 ss0
    v5 = stack_addr.i64 ss1
    v6 = call fn0(v0, v1, v4, v5)
    return v1
}}
"
    )
}

fn settled(load_first: bool) -> String {
    let (before, after) = match load_first {
        true => ("v6 = load.i64 notrap aligned v3", "v8 = iconst.i64 0"),
        false => ("v8 = iconst.i64 0", "v6 = load.i64 notrap aligned v3"),
    };
    format!(
        "
function %f(i64 ! mem(mt0, 0, 0)) -> i64 {{
    ss0 = explicit_slot 16, align = 16
    mt0 = struct 8 {{ 0: i64 }}
    sig0 = (i64, i64) -> i64
    fn0 = %acord_settle sig0
block0(v0: i64):
    v3 = stack_addr.i64 ss0
    v4 = call fn0(v0, v3)
    v5 = load.i64 notrap aligned v0
    {before}
    brif v5, block2, block1

block1:
    {after}
    return v6

block2:
    v7 = iconst.i64 0
    return v7
}}
"
    )
}

fn divided(divisor: &str) -> String {
    format!(
        "
function %f(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp eq v1, v2
    v4 = iconst.i64 1
    v5 = select v3, v4, v1
    v6 = srem v0, {divisor}
    return v6
}}
"
    )
}

fn released(name: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0)) -> i64 {{
    sig0 = (i64) -> i64
    fn0 = %{name} sig0
block0(v0: i64):
    v1 = call fn0(v0)
    return v1
}}
"
    )
}

fn multiplied_before_the_check(factor: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {factor}
    v3 = imul v1, v2
    v4 = iconst.i64 0
    v5 = icmp slt v1, v4
    brif v5, block2, block1

block1:
    v6 = load.i64 notrap aligned v0+8
    v7 = icmp slt v1, v6
    brif v7, block3, block2

block2:
    return v4

block3:
    v8 = iconst.i64 3
    v9 = ishl v3, v8
    v10 = iadd v0, v9
    v11 = load.i64 notrap aligned v10+32
    return v11
}}
"
    )
}

fn bounded_by_a_product_made_twice(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), f64, f64, i64) -> i64 {{
block0(v0: i64, v1: f64, v2: f64, v3: i64):
    v4 = load.i64 notrap aligned v0+8
    v5 = fcvt_from_sint.f64 v4
    v6 = fmul v1, v2
    v7 = fcmp le v6, v5
    v8 = iconst.i64 0
    v9 = icmp sge v3, v8
    v10 = band v7, v9
    brif v10, block1, block2

block1:
    v11 = fcvt_from_sint.f64 v3
    v12 = fmul {second}
    v13 = fcmp lt v11, v12
    brif v13, block3, block2

block2:
    return v8

block3:
    v14 = iconst.i64 3
    v15 = ishl v3, v14
    v16 = iadd v0, v15
    v17 = load.i64 notrap aligned v16+32
    return v17
}}
"
    )
}

fn under_a_difference_made_twice(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = load.i64 notrap aligned v0+8
    v4 = iconst.i64 1
    v5 = isub v1, v4
    v6 = icmp sle v5, v3
    v7 = iconst.i64 0
    v8 = icmp sge v2, v7
    v9 = band v6, v8
    brif v9, block1, block2

block1:
    v10 = iconst.i64 {second}
    v11 = isub v1, v10
    v12 = icmp slt v2, v11
    brif v12, block3, block2

block2:
    return v7

block3:
    v13 = iconst.i64 3
    v14 = ishl v2, v13
    v15 = iadd v0, v14
    v16 = load.i64 notrap aligned v15+32
    return v16
}}
"
    )
}

fn read_from_null(count: i64) -> String {
    format!(
        "
function %f() -> i64 {{
    sig0 = (i64, i64) -> i64
    fn0 = %acord_arr_from_seq sig0
block0:
    v0 = iconst.i64 0
    v1 = iconst.i64 {count}
    v2 = call fn0(v0, v1)
    return v2
}}
"
    )
}

fn stored_at_two_scales(second: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 4 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = load.i64 notrap aligned v0+8
    v7 = iconst.i64 0
    v19 = iconst.i64 64
    v8 = icmp ult v1, v19
    v9 = icmp ult v2, v19
    v11 = band v8, v9
    brif v11, block3, block2

block3:
    v4 = iconst.i64 4
    v5 = imul v2, v4
    v6 = iadd v1, v5
    v10 = icmp slt v6, v3
    brif v10, block1, block2

block1:
    v13 = iconst.i64 2
    v14 = ishl v1, v13
    v15 = iadd v0, v14
    {second}
    v17 = iadd v15, v16
    istore32 notrap aligned v1, v17+32
    return v7

block2:
    return v7
}}
"
    )
}

fn divided_by_a_select_of_a_value_shown_not_zero(guard: &str) -> String {
    format!(
        "
function %f(i64, i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp {guard} v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 -1
    v5 = icmp eq v1, v4
    v6 = iconst.i64 1
    v7 = select v5, v6, v1
    v8 = sdiv v0, v7
    return v8

block2:
    return v2
}}
"
    )
}

fn read_a_row_start(rows: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 4 * len at 8 cap at 16 from 16 up to 0x10, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {rows}
    v3 = icmp ult v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 4
    v5 = ishl v1, v4
    v6 = iadd v0, v5
    v7 = sload32.i64 notrap aligned v6+32
    return v7

block2:
    v8 = iconst.i64 0
    return v8
}}
"
    )
}

fn read_at_half_a_counter(shift: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 4 up to 0x4, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 8
    v3 = icmp ult v1, v2
    brif v3, block1, block2

block1:
    v4 = iconst.i64 {shift}
    v5 = sshr v1, v4
    v6 = iconst.i64 3
    v7 = ishl v5, v6
    v8 = iadd v0, v7
    v9 = load.i64 notrap aligned v8+32
    return v9

block2:
    v10 = iconst.i64 0
    return v10
}}
"
    )
}

fn read_through_a_tuple_slot(slot: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 2 up to 0x2 of tuple(value, (32 + 1 * len at 8 cap at 16 up to 0x100 of text)), 0)) -> i64 {{
block0(v0: i64):
    v1 = load.i64 notrap aligned v0+{slot}
    v2 = load.i64 notrap aligned v1+8
    return v2
}}
"
    )
}

fn read_at_a_clipped_index(low: i64) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 8 up to 0x8, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 {low}
    v3 = iconst.i64 7
    v4 = icmp slt v1, v2
    v5 = icmp sgt v1, v3
    v6 = select v5, v3, v1
    v7 = select v4, v2, v6
    v8 = iconst.i64 3
    v9 = ishl v7, v8
    v10 = iadd v0, v9
    v11 = load.i64 notrap aligned v10+32
    return v11
}}
"
    )
}

fn read_past_a_cancelled_term(keep: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 24 up to 0x18, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = iconst.i64 0
    v4 = iconst.i64 22
    v5 = icmp ult v1, v4
    v6 = icmp ult v2, v4
    v7 = band v5, v6
    brif v7, block1, block2

block1:
    v8 = iconst.i64 23
    v9 = isub v8, v1
    v10 = isub v9, v2
    v11 = iadd {keep}, v10
    v12 = iconst.i64 3
    v13 = ishl v11, v12
    v14 = iadd v0, v13
    v15 = load.i64 notrap aligned v14+32
    return v15

block2:
    return v3
}}
"
    )
}
```

seed Checker::runtime_argument {
    make accepted(resumed("v2 = stack_addr.i64 ss0\n    store notrap v1, v2\n    v3 = stack_addr.i64 ss0+8\n    store notrap v1, v3"))
    break accepted(resumed("v2 = stack_addr.i64 ss0\n    store notrap v1, v2"))
}

seed Checker::filled {
    make accepted(settled(false))
    break accepted(settled(true))
}

seed Checker::divide {
    make accepted(divided("v5"))
    break accepted(divided("v1"))
}

seed Checker::call {
    make accepted(released("acord_arr_release"))
    break accepted(released("acord_arr_forget"))
}

seed Checker::multiply {
    make accepted(multiplied_before_the_check(1))
    break accepted(multiplied_before_the_check(2))
}

seed Checker::binary {
    make accepted(bounded_by_a_product_made_twice("v2, v1"))
    break accepted(bounded_by_a_product_made_twice("v1, v1"))
}

seed Checker::binary {
    make accepted(under_a_difference_made_twice("1"))
    break accepted(under_a_difference_made_twice("0"))
}

seed Checker::runtime_argument {
    make accepted(read_from_null(0))
    break accepted(read_from_null(1))
}

seed Checker::pointer_sum {
    make accepted(stored_at_two_scales("v16 = ishl v5, v13"))
    break accepted(stored_at_two_scales("v18 = iconst.i64 1\n    v16 = ishl v2, v18"))
}

seed Checker::select {
    make accepted(divided_by_a_select_of_a_value_shown_not_zero("ne"))
    break accepted(divided_by_a_select_of_a_value_shown_not_zero("sge"))
}

seed Checker::within {
    make accepted(read_a_row_start(4))
    break accepted(read_a_row_start(5))
}

seed Checker::shift_right {
    make accepted(read_at_half_a_counter(1))
    break accepted(read_at_half_a_counter(0))
}

seed Checker::load {
    make accepted(read_through_a_tuple_slot(40))
    break accepted(read_through_a_tuple_slot(32))
}

seed Checker::select {
    make accepted(read_at_a_clipped_index(0))
    break accepted(read_at_a_clipped_index(-1))
}

seed Checker::register_sum {
    make accepted(read_past_a_cancelled_term("v1"))
    break accepted(read_past_a_cancelled_term("v10"))
}

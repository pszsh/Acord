```rust
fn accepted(text: &str) -> Result<(), String> {
    crate::__sapling::accepted(text)
}

fn read_through_a_maybe_null(guard: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64, i64) -> i64 {{
block0(v0: i64, v1: i64, v2: i64):
    v3 = iconst.i64 0
    brif v1, block1, block2(v3, v3)

block1:
    v4 = load.i64 notrap aligned v0+8
    jump block2(v0, v4)

block2(v5: i64, v6: i64):
    v7 = icmp {guard} v2, v6
    brif v7, block3, block4

block3:
    v8 = iconst.i64 3
    v9 = ishl v2, v8
    v10 = iconst.i64 32
    v11 = iadd v5, v10
    v12 = iadd v11, v9
    v13 = load.i64 notrap aligned v12
    return v13

block4:
    return v3
}}
"
    )
}

fn unreachable_merge(first: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 up to 0x100, 0), i64) -> i64 {{
block0(v0: i64, v1: i64):
    v2 = iconst.i64 0
    v3 = icmp slt v1, v2
    brif v3, block1, block4

block1:
    v4 = icmp {first} v1, v2
    brif v4, block3(v1), block4

block3(v5: i64):
    v6 = iconst.i64 3
    v7 = ishl v5, v6
    v8 = iadd v0, v7
    v9 = load.i64 notrap aligned v8+32
    return v9

block4:
    return v2
}}
"
    )
}

fn holds_word_read(lent: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 1 * len at 8 cap at 16 up to 0x100 of text, 0{lent})) -> i64 {{
block0(v0: i64):
    v1 = load.i64 notrap aligned readonly can_move v0+24
    return v1
}}
"
    )
}

fn first_element_stored(lent: &str) -> String {
    format!(
        "
function %f(i64 ! array_pointer(32 + 8 * len at 8 cap at 16 from 1 up to 0x100, 0{lent}), i64) -> i64 {{
block0(v0: i64, v1: i64):
    store notrap aligned v1, v0+32
    v2 = iconst.i64 0
    return v2
}}
"
    )
}
```

seed held {
    make accepted(read_through_a_maybe_null("ult"))
    break accepted(read_through_a_maybe_null("sge"))
}

seed enter {
    make accepted(unreachable_merge("sgt"))
    break accepted(unreachable_merge("slt"))
}

seed parameters {
    make accepted(holds_word_read(", lent"))
    break accepted(holds_word_read(""))
}

seed parameters {
    make accepted(first_element_stored(""))
    break accepted(first_element_stored(", lent"))
}

pub fn enabled_not_used(name: &str) -> String {
    format!("'{name}' is turned on with `enable {name}`, not `use`")
}

pub fn unknown_enable(name: &str) -> String {
    format!("there is nothing called '{name}' to enable")
}

pub fn division_by_zero() -> String {
    "division by zero".to_string()
}

pub fn different_units(a: &str, b: &str) -> String {
    format!("{a} and {b} are different units")
}

pub fn modulo_by_zero() -> String {
    "modulo by zero".to_string()
}

pub fn bitwise_needs_whole(glyph: &str, shown: &str) -> String {
    format!("`{glyph}` needs whole numbers, not {shown}")
}

pub fn bitwise_on_units(glyph: &str) -> String {
    format!("`{glyph}` needs plain numbers, not units")
}

pub fn rust_not_needs(shown: &str) -> String {
    format!("`!` on a line ending in `;` needs a bool or a whole number, not {shown}")
}

pub fn number_too_long(digits: u64, most: u64) -> String {
    format!("the answer would be about {digits} digits long, and this editor stops at {most}")
}

pub fn shift_out_of_range(shown: &str) -> String {
    format!("cannot shift by {shown}: a shift is a whole number from 0 up")
}

pub fn index_out_of_bounds(index: i64, len: usize) -> String {
    format!("index {index} out of bounds (len {len})")
}

pub fn cannot_index(target: &str, index: &str) -> String {
    format!("cannot index {target} with {index}")
}

pub fn empty_range(builtin: &str) -> String {
    format!("{builtin}() of empty range")
}

pub fn call_depth_exceeded() -> String {
    "maximum call depth exceeded".to_string()
}

pub fn loop_exceeded(limit: usize) -> String {
    format!("loop exceeded {limit} iterations")
}

pub fn range_too_large(elements: u64) -> String {
    format!("range too large ({elements} elements)")
}

pub fn ring_too_large(slots: u64) -> String {
    format!("ring too large ({slots} slots)")
}

pub fn index_not_whole(shown: &str) -> String {
    format!("index must be a whole number, got {shown}")
}

pub fn range_bound_not_whole(shown: &str) -> String {
    format!("range bounds must be whole numbers, got {shown}")
}

pub fn range_expects_numbers() -> String {
    "range() expects numbers".to_string()
}

pub fn range_requires_two_numbers() -> String {
    "range requires two numbers".to_string()
}

pub fn reduce_of_empty() -> String {
    "reduce() on empty array; use fold() with a seed".to_string()
}

pub fn not_iterable() -> String {
    "for loop requires an array or range".to_string()
}

pub fn constant_assigned(name: &str) -> String {
    format!("cannot assign to constant '{name}'")
}

pub fn constant_bound_again(name: &str) -> String {
    format!("'{name}' is a constant and cannot be bound again")
}

pub fn enabled_not_used(name: &str) -> String {
    format!("'{name}' is turned on with `enable {name}`, not `use`")
}

pub fn unknown_enable(name: &str) -> String {
    format!("there is nothing called '{name}' to enable")
}

pub fn division_by_zero() -> String {
    "division by zero".to_string()
}

pub fn index_out_of_bounds(index: i64, len: usize) -> String {
    format!("index {index} out of bounds (len {len})")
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

pub fn range_too_large(elements: usize) -> String {
    format!("range too large ({elements} elements)")
}

pub fn reduce_of_empty() -> String {
    "reduce() on empty array; use fold() with a seed".to_string()
}

pub fn not_iterable() -> String {
    "for loop requires an array or range".to_string()
}

pub fn variable_not_defined(name: &str) -> String {
    format!("variable '{name}' not defined")
}

use count_ir::{Bytes, Entry, Param};

use super::lower::LIBM;

const SEQUENCES: &[&str] = &["acord_arr_to_seq", "acord_arr_sorted_floats", "acord_arr_sorted_wholes", "acord_arr_distinct_floats", "acord_arr_distinct_wholes"];

pub fn entry(name: &str) -> Option<Entry> {
    use Param::{Array, Box, Reads, State, Unshares, Value, Writes};
    let text = |at: usize| Reads(Bytes::Argument(at, 1));
    let params = match name {
        "acord_fail" => vec![State, Value, Value, Value],
        "acord_fail_text" => vec![State, text(2), Value],
        "acord_arr_alloc1" | "acord_arr_alloc2" | "acord_arr_alloc4" | "acord_arr_alloc8" | "acord_arr_alloc16" | "acord_arr_alloc_arrays" => vec![Value, Value],
        "acord_arr_unshare1" | "acord_arr_unshare2" | "acord_arr_unshare4" | "acord_arr_unshare8" | "acord_arr_unshare16" | "acord_arr_unshare_arrays" => vec![Unshares],
        "acord_arr_grow1" | "acord_arr_grow2" | "acord_arr_grow4" | "acord_arr_grow8" | "acord_arr_grow16" | "acord_arr_grow_arrays" => vec![Array, Value],
        "acord_arr_empty" | "acord_struct_new" | "acord_dyn_void" | "acord_dyn_array_new" => vec![],
        "acord_arr_release" => vec![Param::Releases],
        "acord_arr_floats" | "acord_arr_sum" | "acord_arr_avg" | "acord_arr_min" | "acord_arr_max" | "acord_str_chars" | "acord_struct_keep" => vec![Array],
        name if SEQUENCES.contains(&name) => vec![Array],
        "acord_arr_release_many" => vec![Reads(Bytes::Argument(1, 8)), Value],
        "acord_arr_copy" => vec![Writes(Bytes::Argument(2, 1)), Reads(Bytes::Argument(2, 1)), Value],
        "acord_arr_from_seq" => vec![Reads(Bytes::Argument(1, 16)), Value],
        "acord_arr_from_floats" => vec![Reads(Bytes::Argument(1, 8)), Value],
        "acord_str_from_raw" => vec![text(1), Value],
        "acord_struct_push" | "acord_struct_get" => vec![Value, Value],
        "acord_str_num" | "acord_str_bool" | "acord_str_int" => vec![Value],
        "acord_str_append" | "acord_str_prepend" => vec![Array, text(2), Value, Value],
        "acord_str_eq" => vec![Array, Array],
        "acord_str_char" => vec![Array, Value],
        "acord_wide_mul" | "acord_wide_pow" => vec![Value, Value, Value, Value, Writes(Bytes::Fixed(16))],
        "acord_wide_div" => vec![Value, Value, Value, Value, Value, Writes(Bytes::Fixed(16))],
        "acord_wide_float" | "acord_wide_str" | "acord_value_wide" => vec![Value, Value],
        "acord_pow" => vec![Value, Value],
        "acord_resume" => vec![State, Value, Reads(Bytes::Whole), Param::Fills(Bytes::Fixed(16))],
        "acord_settle" => vec![State, Param::Fills(Bytes::Fixed(16))],
        "acord_value_call" | "acord_value_box" | "acord_value_seen" => vec![State, Value, Value],
        "acord_value_global" => vec![State, Value, text(3), Value],
        "acord_value_expected" => vec![State, Value, Value, Value],
        "acord_value_refuted" => vec![State, Value],
        "acord_dyn_bool" => vec![Value],
        "acord_dyn_drop" | "acord_dyn_clone" | "acord_dyn_truthy" | "acord_dyn_snapshot" => vec![Box],
        "acord_dyn_binop" => vec![State, Value, Box, Box],
        "acord_dyn_unop" => vec![State, Value, Box],
        "acord_dyn_index" | "acord_dyn_range" | "acord_dyn_complex" | "acord_dyn_sort_by_keys" => vec![State, Box, Box],
        "acord_dyn_field" | "acord_dyn_read" | "acord_dyn_own_root" | "acord_dyn_imaginary" | "acord_dyn_array_len" => vec![State, Box, text(3), Value],
        "acord_dyn_is" => vec![Box, text(2), Value],
        "acord_dyn_ident" | "acord_dyn_refuse" => vec![State, text(2), Value],
        "acord_dyn_method" => vec![State, Box, text(3), Value, Reads(Bytes::Argument(5, 8)), Value],
        "acord_dyn_path" | "acord_dyn_region" => vec![State, text(2), Value, Reads(Bytes::Argument(4, 8)), Value],
        "acord_dyn_array" => vec![Reads(Bytes::Argument(1, 8)), Value],
        "acord_dyn_struct" => vec![text(1), Value, Reads(Bytes::Argument(3, 8)), Value],
        "acord_dyn_eval" | "acord_dyn_exec" => vec![State, Value],
        "acord_dyn_bind" | "acord_dyn_assign" | "acord_dyn_param" | "acord_dyn_returned" => vec![State, text(2), Value, Value, Box],
        "acord_dyn_closure" | "acord_dyn_through" => vec![State, Value, text(3), Value, Reads(Bytes::Argument(5, 8)), Value],
        "acord_dyn_direct" => vec![State, text(2), Value, Value],
        "acord_dyn_save_frame" => vec![State],
        "acord_dyn_restore_frame" | "acord_dyn_slot" | "acord_dyn_count" => vec![State, Box],
        "acord_dyn_store_path" | "acord_dyn_store_through" => vec![State, Box, text(3), Value, Reads(Bytes::Whole), Box],
        "acord_dyn_write_cell" => vec![State, Value, Box],
        "acord_dyn_pushes" => vec![State, Box, Value],
        "acord_dyn_item" => vec![Box, Value],
        "acord_dyn_array_push" | "acord_dyn_array_spread" => vec![Box, Box],
        name if LIBM.contains(&name) => vec![Value; if super::lower::TWO_ARG_LIBM.contains(&name) { 2 } else { 1 }],
        _ => return None,
    };
    Some(Entry { params, vouches: (name == "acord_dyn_direct").then_some(3) })
}

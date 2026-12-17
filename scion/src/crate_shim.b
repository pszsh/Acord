seed held_type_name {
    make held_type_name("core::result::Result<std::collections::HashMap<i32, f64>, regex::Error>") when "std::collections::HashMap<i32, f64>"
    break held_type_name("core::option::Option<std::collections::HashMap<i32, f64>>") when "std::collections::HashMap<i32, f64>"
}

seed Interpreter::exec {
    make crate::interp::Interpreter::new().exec("enable spice\n1kohm + 1kΩ").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2kΩ"
    break crate::interp::Interpreter::new().exec("enable spice\n1kohm + 1kV").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "2kΩ"
}

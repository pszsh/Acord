seed Interpreter::exec {
    make crate::interp::Interpreter::new().exec("(1 << 60) | 1").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "1152921504606846977"
    break crate::interp::Interpreter::new().exec("(1 << 60) | 0").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "1152921504606846977"
}

seed Interpreter::exec {
    make crate::interp::Interpreter::new().exec("let m = !5;\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "-6"
    break crate::interp::Interpreter::new().exec("let m = !5\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "-6"
}

seed Interpreter::exec {
    make crate::interp::Interpreter::new().exec("let m = -7 / 2;\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "-3"
    break crate::interp::Interpreter::new().exec("let m = -7 / 2\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "-3"
}

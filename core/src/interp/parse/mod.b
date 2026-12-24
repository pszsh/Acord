seed Interpreter::exec {
    make crate::interp::Interpreter::new().exec("let m = 7.0 / 2;\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3.5"
    break crate::interp::Interpreter::new().exec("let m = 7 / 2;\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3.5"

    seed Interpreter::exec {
        make crate::interp::Interpreter::new().exec("fn h(x: f64) -> f64 { return x / 2; }\nlet m = h(7);\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3.5"
        break crate::interp::Interpreter::new().exec("fn h(x: int) -> f64 { return x / 2; }\nlet m = h(7);\nm").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "3.5"
    }
}

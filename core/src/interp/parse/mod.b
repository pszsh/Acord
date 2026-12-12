seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "let m = 7.0 / 2;\nm")[0]) when "3.5"
    break Value::display(Interpreter::exec(Interpreter::new(), "let m = 7 / 2;\nm")[0]) when "3.5"

    seed Interpreter::exec {
        make Value::display(Interpreter::exec(Interpreter::new(), "fn h(x: f64) -> f64 { return x / 2; }\nlet m = h(7);\nm")[0]) when "3.5"
        break Value::display(Interpreter::exec(Interpreter::new(), "fn h(x: int) -> f64 { return x / 2; }\nlet m = h(7);\nm")[0]) when "3.5"
    }
}

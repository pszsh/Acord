seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "(1 << 60) | 1")[0]) when "1152921504606846977"
    break Value::display(Interpreter::exec(Interpreter::new(), "(1 << 60) | 0")[0]) when "1152921504606846977"
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "let m = !5;\nm")[0]) when "-6"
    break Value::display(Interpreter::exec(Interpreter::new(), "let m = !5\nm")[0]) when "-6"
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "let m = -7 / 2;\nm")[0]) when "-3"
    break Value::display(Interpreter::exec(Interpreter::new(), "let m = -7 / 2\nm")[0]) when "-3"
}

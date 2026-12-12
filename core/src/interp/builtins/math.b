seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet zs = [3, 5];;[4, 12]\nabs(zs)")[0]) when "[5, 13]"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nabs([3, 5])")[0]) when "[5, 13]"
}

seed Interpreter::exec {
    make Interpreter::exec(Interpreter::new(), "enable complex\nhypot(5)") when Err("hypot() expects 2 arguments (or 1 complex number)")
    break Interpreter::exec(Interpreter::new(), "enable complex\nhypot(3;;4)") when Err("hypot() expects 2 arguments (or 1 complex number)")
}

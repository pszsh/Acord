seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "fn square(x) { x * x }\nlet root = solve!(x, square)\nroot(4)")[0]) when "2"
    break Value::display(Interpreter::exec(Interpreter::new(), "fn square(x) { x * x }\nlet root = solve!(x, square)\nroot(9)")[0]) when "2"
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable SI\nfn layers(n) { n * 0.24mm }\nlet count = solve!(n, layers)\ncount(10mm)")[0]) when "41.6666666667"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable SI\nfn layers(n) { n * 0.24mm }\nlet count = solve!(n, layers)\ncount(1mm)")[0]) when "41.6666666667"
}

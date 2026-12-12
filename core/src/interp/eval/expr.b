seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet z = 3;;4\nlen(z[0])")[0]) when "2"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nlet z = [3];;[4]\nlen(z[0])")[0]) when "2"
}

seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = (3;;4) * ohm\nz[0][1]")[0]) when "4Ω"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable complex\nenable SI\nlet z = 3;;4\nz[0][1]")[0]) when "4Ω"
}

seed Interpreter::exec {
    make Interpreter::exec(Interpreter::new(), "true[0]") when Err("cannot index bool with number")
    break Interpreter::exec(Interpreter::new(), "true[0.5]") when Err("cannot index bool with number")
}

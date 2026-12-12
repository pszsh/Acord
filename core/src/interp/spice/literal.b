seed Interpreter::exec {
    make Value::display(Interpreter::exec(Interpreter::new(), "enable spice\n1kohm + 1kΩ")[0]) when "2kΩ"
    break Value::display(Interpreter::exec(Interpreter::new(), "enable spice\n1kohm + 1kV")[0]) when "2kΩ"
}

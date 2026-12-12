seed Interpreter::eval {
    let interp = Interpreter::new()
    let ran = Interpreter::exec(interp, "enum Color { Red, Green, Blue }")
    make Value::display(Interpreter::eval(interp, "Color::Green")) when "Color::Green"
    break Value::display(Interpreter::eval(interp, "Color::Purple")) when "Color::Green"
}

seed Interpreter::exec {
    let interp = Interpreter::new()
    make Interpreter::exec(interp, "enum Color { Red }\nlet c: Color = 5") when Err("cannot bind 5 to 'c': cannot coerce number 5 to Color")
    break Interpreter::exec(interp, "enum Color { Red }\nlet c: Color = Color::Red") when Err("cannot bind 5 to 'c': cannot coerce number 5 to Color")
}

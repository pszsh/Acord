seed Interpreter::eval {
    let mut interp = Interpreter::new()
    interp.exec("enum Color { Red, Green, Blue }").unwrap()
    make interp.eval("Color::Green").map_or_else(|e| e.message, |v| v.display()) when "Color::Green"
    break interp.eval("Color::Purple").map_or_else(|e| e.message, |v| v.display()) when "Color::Green"
}

seed Interpreter::exec {
    make Interpreter::new().exec("enum Color { Red }\nlet c: Color = 5").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "cannot bind 5 to 'c': cannot coerce number 5 to Color"
    break Interpreter::new().exec("enum Color { Red }\nlet c: Color = Color::Red").map_or_else(|e| e.message, |v| v.map_or(String::new(), |v| v.display())) when "cannot bind 5 to 'c': cannot coerce number 5 to Color"
}

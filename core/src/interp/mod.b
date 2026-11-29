```rust
pub(crate) fn shown_after(program: &str, expr: &str) -> Result<String, String> {
    let mut interp = Interpreter::new();
    interp.exec(program).map_err(|d| d.message)?;
    interp.eval(expr).map(|v| v.display()).map_err(|d| d.message)
}
```

seed Interpreter::eval {
    make shown_after("enum Color { Red, Green, Blue }", "Color::Green") when "Color::Green"
    break shown_after("enum Color { Red, Green, Blue }", "Color::Purple") when "Color::Green"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red, Green }", "[Color::Red, Color::Green]") when "[Color::Red, Color::Green]"
    break shown_after("enum Color { Red, Green }", "[Color::Red, Color::Green]") when "[Color::Red, Color::Blue]"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red, Green }", "Color::Purple") when Err("`Color` has no variant `Purple`")
    break shown_after("enum Color { Red, Green }", "Color::Green") when Err("`Color` has no variant `Purple`")
}

seed Interpreter::eval {
    make shown_after("enum Color { Red }\nenum Shade { Red }", "Color::Red == Color::Red") when "true"
    break shown_after("enum Color { Red }\nenum Shade { Red }", "Color::Red == Color::Red") when "false"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red }\nenum Shade { Red }", "Color::Red == Shade::Red") when "false"
    break shown_after("enum Color { Red }\nenum Shade { Red }", "Color::Red != Shade::Red") when "false"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red }\nenum Shade { Red }", "Color::Red is Color") when "true"
    break shown_after("enum Color { Red }\nenum Shade { Red }", "Shade::Red is Color") when "true"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red, Green }\nlet c: Color = Color::Green", "c") when "Color::Green"
    break shown_after("enum Color { Red, Green }\nlet c: Color = Color::Green", "c") when "Color::Red"
}

seed Interpreter::eval {
    make shown_after("enum Color { Red }\nlet c: Color = 5", "c") when Err("cannot bind 5 to 'c': cannot coerce number 5 to Color")
    break shown_after("enum Color { Red }\nlet c: Color = Color::Red", "c") when Err("cannot bind 5 to 'c': cannot coerce number 5 to Color")
}

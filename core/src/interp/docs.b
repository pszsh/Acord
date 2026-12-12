seed Interpreter::doc {
    let interp = Interpreter::new()
    let ran = Interpreter::exec(interp, "enum Color {\n    /// The red one.\n    Red,\n    Green\n}")
    make Interpreter::doc(interp, "Color") when ["enum Color { Red, Green }\n\nVariants\n  Red    The red one.\n  Green"]
    break Interpreter::doc(interp, "Colour") when ["enum Color { Red, Green }\n\nVariants\n  Red    The red one.\n  Green"]
}

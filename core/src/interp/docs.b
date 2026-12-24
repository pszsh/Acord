seed Interpreter::doc {
    let mut interp = Interpreter::new()
    interp.exec("enum Color {\n    /// The red one.\n    Red,\n    Green\n}").unwrap()
    make interp.doc("Color").unwrap_or_default() when "enum Color { Red, Green }\n\nVariants\n  Red    The red one.\n  Green"
    break interp.doc("Colour").unwrap_or_default() when "enum Color { Red, Green }\n\nVariants\n  Red    The red one.\n  Green"
}

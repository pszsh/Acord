```rust
fn page(program: &str, term: &str) -> Result<String, String> {
    let mut interp = Interpreter::new();
    interp.exec(program).map_err(|d| d.message)?;
    interp.doc(term).ok_or_else(|| format!("`{term}` has no page"))
}
```

seed Interpreter::doc {
    make page("", "enum") when "Enum declaration. Names a type and its variants: `enum Color { Red, Green, Blue }`. A variant is a value: `Color::Red`"
    break page("", "enum") when "Enum declaration. Names a type and its variants: `enum Color { Red, Green, Blue }`"
}

seed Interpreter::doc {
    make page("", "println") when "A formatted line, shown where it is evaluated. `{}` takes the next argument, `{:?}` shows its debug form: `println!(\"sum: {}\", total)`"
    break page("", "println") when "A formatted line, shown where it is evaluated. `{}` takes the next argument: `println!(\"sum: {}\", total)`"
}

seed Interpreter::doc {
    make page("", "format") when "Formatted text. `{}` takes the next argument, `{:?}` shows its debug form: `format!(\"{} + {} = {}\", a, b, a + b)`"
    break page("", "format") when "Formatted text. `{}` takes the next argument: `format!(\"{}\", a)`"
}

seed Interpreter::doc {
    make page("enum Color {\n    /// The red one.\n    Red,\n    Green\n}", "Color") when "enum Color { Red, Green }\n\nVariants\n  Red    The red one.\n  Green"
    break page("enum Color {\n    /// The red one.\n    Red,\n    Green\n}", "Color") when "enum Color { Red, Green }\n\nFields\n  Red    The red one.\n  Green"
}

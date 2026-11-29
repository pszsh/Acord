```rust
fn cordial_spans(line: &str) -> Result<String, String> {
    let spans = highlight_code_spans(line, &std::collections::HashMap::new(), &SyntaxRules::cordial());
    Ok(spans.iter().map(|(at, kind)| format!("{}..{} {kind}", at.start, at.end)).collect::<Vec<_>>().join(", "))
}
```

seed is_cordial_definition {
    make cordial_spans("enum Color {") when "0..4 65, 5..10 66, 11..12 63"
    break cordial_spans("Enum Color {") when "0..4 65, 5..10 66, 11..12 63"
}

seed is_cordial_definition {
    make cordial_spans("pub enum Mode {") when "0..3 57, 4..8 65, 9..13 66, 14..15 63"
    break cordial_spans("pub Struct Mode {") when "0..3 57, 4..8 65, 9..13 66, 14..15 63"
}

seed is_cordial_builtin {
    make cordial_spans("println!(\"hi\")") when "0..7 58, 7..8 62, 8..9 63, 9..13 60, 13..14 63"
    break cordial_spans("print(\"hi\")") when "0..7 58, 7..8 62, 8..9 63, 9..13 60, 13..14 63"
}

seed is_cordial_builtin {
    make cordial_spans("let s = format!(\"x\")") when "0..3 57, 6..7 62, 8..14 58, 14..15 62, 15..16 63, 16..19 60, 19..20 63"
    break cordial_spans("let s = frmat!(\"x\")") when "0..3 57, 6..7 62, 8..14 58, 14..15 62, 15..16 63, 16..19 60, 19..20 63"
}

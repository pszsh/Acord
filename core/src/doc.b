```rust
fn kinds(text: &str) -> Result<String, String> {
    Ok(classify_document(text).iter().map(|line| format!("{:?}", line.kind)).collect::<Vec<_>>().join(" "))
}
```

seed classify_document {
    make kinds("enum Color { Red, Green }") when "Cordial"
    break kinds("Enums are one of the basics") when "Cordial"
}

seed classify_document {
    make kinds("pub enum Mode { Fast, Slow }") when "Cordial"
    break kinds("pub enums are not a thing") when "Cordial"
}

seed classify_document {
    make kinds("enum Color {\n    Red,\n    Green\n}") when "Cordial Cordial Cordial Cordial"
    break kinds("enum Color {\n    Red,\n    Green\n}") when "Cordial Markdown Markdown Markdown"
}

seed classify_document {
    make kinds("println!(\"hi\")") when "Eval"
    break kinds("println!(\"hi\")") when "Markdown"
}

seed classify_document {
    make kinds("println!(\"hi\");") when "Eval"
    break kinds("print!(\"hi\");") when "Eval"
}

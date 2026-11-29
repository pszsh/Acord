```rust
fn document_shown(text: &str) -> Result<String, String> {
    let out = evaluate_document(text);
    match out.results.as_slice() {
        [one] => Ok(format!("{} {} {}", one.line, one.format, one.result)),
        other => Err(format!("{text}: gave {} results and {:?} errors", other.len(), out.errors)),
    }
}
```

seed evaluate_document {
    make document_shown("println!(\"hi\")") when "0 inline hi"
    break document_shown("print!(\"hi\")") when "0 inline hi"
}

seed evaluate_document {
    make document_shown("/= println!(\"total: {}\", 2 + 3)") when "0 inline total: 5"
    break document_shown("/= println!(\"total: {}\", 2 + 4)") when "0 inline total: 5"
}

seed evaluate_document {
    make document_shown("/= format!(\"total: {}\", 2 + 3)") when "0 inline total: 5"
    break document_shown("/= format!(\"total {}\", 2 + 3)") when "0 inline total: 5"
}

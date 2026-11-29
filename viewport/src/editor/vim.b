```rust
fn next_from(from: usize, back: bool) -> Result<usize, String> {
    next_match(&[2..3, 7..8, 12..13], from, back).ok_or_else(|| "no match was picked".to_string())
}

fn line_of(text: &str, line: usize) -> String {
    text[line_range(text, line)].to_string()
}
```

seed next_match {
    make next_from(2, false) when 7
    make next_from(12, false) when 2
    make next_from(7, true) when 2
    make next_from(2, true) when 12
    break next_from(7, false) when 7
}

seed line_range {
    make line_of("ab\ncd\nef", 1) when "cd\n"
    make line_of("ab\ncd\nef", 2) when "ef"
    break line_of("ab\ncd\nef", 1) when "cd\ne"
}

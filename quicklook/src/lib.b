```rust
fn dark_colour_of(source: &str, extension: &str, word: &str) -> Result<String, String> {
    let shown = page("sample", source, extension);
    let closing = format!(">{word}</span>");
    let at = shown.find(&closing).ok_or_else(|| format!("`{word}` has no span of its own"))?;
    let opening = shown[..at].rfind("<span class=\"").ok_or("the span has no class")?;
    let class = &shown[opening + "<span class=\"".len()..at - 1];
    let dark = &shown[shown.find("@media (prefers-color-scheme: dark)").ok_or("the page has no dark colours")?..];
    let rule = format!(".{class}{{color:");
    let start = dark.find(&rule).ok_or_else(|| format!("no dark colour for .{class}"))? + rule.len();
    Ok(dark[start..start + 7].to_string())
}

fn table_html(source: &str) -> String {
    body(source, "md").html
}

fn lines(count: usize) -> String {
    vec!["x"; count].join("\n")
}

fn keyword_colour() -> String {
    hex(KICAD.mauve)
}

fn note_after(lines_past_the_cap: usize) -> Result<String, String> {
    capped(&lines(MAX_LINES + lines_past_the_cap)).note().ok_or_else(|| "no note".to_string())
}

fn note_for_one_line_past_the_cap() -> String {
    format!("Showing the first {MAX_LINES} of {} lines.", MAX_LINES + 1)
}
```

seed body {
    make dark_colour_of("unsafe fn f() {}\n", "rs", "unsafe") when keyword_colour()
    break dark_colour_of("unsafe fn f() {}\n", "txt", "unsafe") when keyword_colour()
}

seed body {
    let table = "<table class=\"acord-table\"><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>"
    make table_html("| a | b |\n|---|---|\n| 1 | 2 |") when table
    break table_html("| a | b |\n| 1 | 2 |") when table
}

seed capped {
    make note_after(1) when note_for_one_line_past_the_cap()
    break note_after(0) when note_for_one_line_past_the_cap()
}

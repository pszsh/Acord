```rust
fn recorded(build: &str) -> Record {
    Record { build: build.to_string(), choices: Choices { spore: true, sapling: false, command: true, fonts: true } }
}

fn asked_of(recorded_build: &str, opened_by: &str) -> String {
    format!("{:?}", asking(Some(&recorded(recorded_build)), opened_by))
}

fn read_back_as_written(misspelt: bool) -> Result<bool, String> {
    let written = written(&recorded("aaaa"));
    let written = if misspelt { written.replace("spore=", "spores=") } else { written };
    Ok(parsed(&written)? == recorded("aaaa"))
}
```

seed asking {
    make asked_of("aaaa", "bbbb") when "AllButNotes"
    break asked_of("aaaa", "aaaa") when "AllButNotes"
}

seed parsed {
    make read_back_as_written(false)
    break read_back_as_written(true)
}

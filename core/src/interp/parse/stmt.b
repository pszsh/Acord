```rust
fn refusal(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source) {
        Ok(parsed) => Err(format!("{source}: parsed as {parsed:?}")),
        Err(refused) => Ok(refused.message),
    }
}

fn enum_written(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [Stmt::EnumDef { name, variants, public, .. }] => Ok(format!("{public} {name} [{}]", variants.join(" "))),
        other => Err(format!("{source}: parsed as {other:?}, not one enum")),
    }
}

fn variant_docs(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [Stmt::EnumDef { doc, .. }] => {
            Ok(doc.members.iter().map(|(name, text)| format!("{name}={text}")).collect::<Vec<_>>().join(" "))
        }
        other => Err(format!("{source}: parsed as {other:?}, not one enum")),
    }
}
```

seed Parser::parse_if_value {
    make refusal("let su = if (p) { -1 }\nlet q = 2") when "an `if` used as a value needs an `else`"
    break refusal("let su = if (p) { -1 } else if (q) { 0 } else { 1 }") when "an `if` used as a value needs an `else`"
}

seed Parser::parse_enum_def {
    make enum_written("enum Color { Red, Green, Blue }") when "false Color [Red Green Blue]"
    break enum_written("enum Color { Red, Green, Blue }") when "false Color [Red Green]"
}

seed Parser::parse_enum_def {
    make enum_written("pub enum Mode { Fast, Slow }") when "true Mode [Fast Slow]"
    break enum_written("pub enum Mode { Fast, Slow }") when "false Mode [Fast Slow]"
}

seed Parser::parse_enum_def {
    make enum_written("enum Empty {}") when "false Empty []"
    break enum_written("enum Empty {}") when "false Empty"
}

seed Parser::parse_enum_def {
    make refusal("enum Color { Red, Red }") when "`Red` already names a variant of `Color`"
    break refusal("enum Color { Red, Blue }") when "`Red` already names a variant of `Color`"
}

seed Parser::parse_enum_def {
    make variant_docs("enum Color {\n    /// The red one.\n    Red,\n    Green\n}") when "Red=The red one."
    break variant_docs("enum Color {\n    /// The red one.\n    Red\n}") when "Green=The green one."
}

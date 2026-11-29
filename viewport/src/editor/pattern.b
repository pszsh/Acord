```rust
fn replaced(query: &str, text: &str, template: &str) -> Result<String, String> {
    let pattern = Pattern::written(query, Flags::default())?;
    let mut out = String::new();
    let mut from = 0;
    for range in pattern.found(text) {
        out.push_str(&text[from..range.start]);
        out.push_str(&pattern.replacement(text, range.start, template));
        from = range.end;
    }
    out.push_str(&text[from..]);
    Ok(out)
}

fn found(query: &str, text: &str) -> Result<Vec<String>, String> {
    let pattern = Pattern::written(query, Flags::default())?;
    Ok(pattern.found(text).into_iter().map(|range| text[range].to_string()).collect())
}

fn searched_for(after_slash: &str, text: &str) -> Result<Vec<String>, String> {
    Ok(Pattern::searched(after_slash)?.found(text).into_iter().map(|range| text[range].to_string()).collect())
}
```

seed Pattern::written {
    make found("[a-z]", "ab123cd") when ["a", "b", "c", "d"]
    make found("[1-9]", "ab123cd") when ["1", "2", "3"]
    make found("[a|b]", "a|bc") when ["a", "|", "b"]
    make found("/[[abc][def]]/g", "ab123cd") when ["a", "b", "c", "d"]
    break found("[a-c]", "ab123cd") when ["a", "b", "c", "d"]

    seed Pattern::written {
        make found("^\\w", "ab\ncd") when ["a", "c"]
        make found("/^\\w/g", "ab\ncd") when ["a"]
        break found("/^\\w/g", "ab\ncd") when ["a", "c"]
    }

    seed Pattern::written {
        make found("/b/gi", "abAB") when ["b", "B"]
        make found("/b/i", "abAB") when ["b"]
        break found("/b/g", "abAB") when ["b", "B"]
    }

    seed Pattern::replacement {
        make replaced("^(é)(\\w)", "éx\néy", "$2$1") when "xé\nyé"
        break replaced("^(é)(\\w)", "éx\néy", "$3$1") when "xé\nyé"
    }

    seed Pattern::searched {
        make searched_for("b/gi", "abAB") when ["b", "B"]
        make searched_for("^b", "b\nb") when ["b", "b"]
        break searched_for("b/g", "abAB") when ["b", "B"]
    }
}

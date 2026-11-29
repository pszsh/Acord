```rust
fn new_document_unsaved(text: &str) -> bool {
    counts_as_unsaved(None, text, None, Path::new("/notes"))
}
```

seed counts_as_unsaved {
    make new_document_unsaved("# whatevah\nlet tau = pi")
    break new_document_unsaved("# ")
}

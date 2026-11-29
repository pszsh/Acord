```rust
fn matches_after_replacing_all_and_undoing(bar_open: bool) -> usize {
    use crate::editor::Message;
    let mut ed = crate::editor::EditorState::new();
    ed.set_text("ab ab");
    ed.update(Message::ToggleFind);
    ed.update(Message::FindQueryChanged(String::from("ab")));
    ed.update(Message::ReplaceQueryChanged(String::from("x")));
    ed.update(Message::ReplaceAll);
    ed.find.visible = bar_open;
    ed.update(Message::Undo);
    ed.find.matches.len()
}

fn painted(start: usize, end: usize) -> Vec<String> {
    found_on_lines("ab\ncd", 10, &[(start..end, Tint::Yellow)]).into_iter().map(|found| format!("line {}: {:?}", found.line, found.range)).collect()
}
```

seed text_hash {
    make matches_after_replacing_all_and_undoing(true) when 2
    break matches_after_replacing_all_and_undoing(false) when 2
}

seed found_on_lines {
    make painted(11, 14) when ["line 0: 1..2", "line 1: 0..1"]
    make painted(4, 9) when []
    break painted(11, 13) when ["line 0: 1..2", "line 1: 0..1"]
}

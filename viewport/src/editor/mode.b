```rust
fn escaped(view_shows: &str, escape_reaches_live: bool, mode: &str, inserting: bool) -> String {
    let view = match view_shows {
        "editor" => crate::editor::Message::SetSourceView,
        _ => crate::editor::Message::SetRenderMode(RenderMode::View),
    };
    let mode = match mode {
        "live" => RenderMode::Live,
        "view" => RenderMode::View,
        _ => RenderMode::Editor,
    };
    format!("{:?}", escaped_to(mode, inserting, view, escape_reaches_live))
}
```

seed escaped_to {
    make escaped("editor", true, "editor", true) when "SetSourceView"
    make escaped("live", true, "editor", true) when "SetRenderMode(View)"
    make escaped("editor", false, "editor", false) when "SetRenderMode(Editor)"
    make escaped("live", false, "view", true) when "SetRenderMode(Editor)"
    break escaped("live", true, "view", true) when "SetRenderMode(Editor)"
}

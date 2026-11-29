```rust
struct Plot(PathBuf);

impl Drop for Plot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn plot(name: &str) -> Plot {
    let at = std::env::temp_dir().join(format!("acord-workspace-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&at);
    fs::create_dir_all(at.join("root/notes")).expect("the test folders are made");
    Plot(fs::canonicalize(at).expect("the test folder resolves"))
}

fn saved_after(name: &str, written: &[u8]) -> Result<Vec<String>, String> {
    let plot = plot(name);
    let root = plot.0.join("root");
    let file = root.join("notes/a.md");
    fs::write(&file, b"one").map_err(|why| why.to_string())?;
    let workspace = Workspace::open(&root, &plot.0.join("stores")).map_err(|why| why.to_string())?;
    workspace.remember(&file).map_err(|why| why.to_string())?;
    fs::write(&file, b"two").map_err(|why| why.to_string())?;
    workspace.remember(&file).map_err(|why| why.to_string())?;
    fs::write(&file, written).map_err(|why| why.to_string())?;
    let saved = workspace.saved_since_opened().map_err(|why| why.to_string())?;
    Ok(saved.iter().map(|path| path.strip_prefix(&root).expect("under the root").display().to_string()).collect())
}

fn reverted(name: &str, remembered: bool) -> Result<String, String> {
    let plot = plot(name);
    let root = plot.0.join("root");
    let file = root.join("notes/a.md");
    fs::write(&file, b"one").map_err(|why| why.to_string())?;
    let workspace = Workspace::open(&root, &plot.0.join("stores")).map_err(|why| why.to_string())?;
    if remembered {
        workspace.remember(&file).map_err(|why| why.to_string())?;
    }
    fs::write(&file, b"two").map_err(|why| why.to_string())?;
    workspace.revert(&file).map_err(|why| why.to_string())?;
    fs::read_to_string(&file).map_err(|why| why.to_string())
}

fn statuses(porcelain: &[u8]) -> Vec<(String, GitMark)> {
    parse_status(Path::new("/top"), porcelain).into_iter().map(|(path, mark)| (path.display().to_string(), mark)).collect()
}

fn changed_numbers(original: &str, current: &str) -> (Vec<usize>, Vec<usize>) {
    let (gone, came) = changed_lines(original, current);
    (gone.into_iter().map(|(line, _)| line).collect(), came.into_iter().map(|(line, _)| line).collect())
}

fn saved_after_writing(name: &str, text: &str) -> Result<Vec<String>, String> {
    saved_after(name, text.as_bytes())
}

fn renamed(with_origin: bool) -> Vec<String> {
    let porcelain: &[u8] = match with_origin {
        true => b" M src/a.rs\0R  b.md\0old.md\0?? new.txt\0",
        false => b" M src/a.rs\0R  b.md\0?? new.txt\0",
    };
    statuses(porcelain).into_iter().map(|(path, mark)| format!("{path} {mark:?}")).collect()
}

fn gone_lines(original: &str, current: &str) -> Vec<usize> {
    changed_numbers(original, current).0
}

fn came_lines(original: &str, current: &str) -> Vec<usize> {
    changed_numbers(original, current).1
}
```

seed Workspace::saved_since_opened {
    make saved_after_writing("twice", "two") when ["notes/a.md"]
    break saved_after_writing("back", "one") when ["notes/a.md"]
}

seed Workspace::revert {
    make reverted("revert", true) when "one"
    break reverted("unremembered", false) when "one"
}

seed parse_status {
    make renamed(true) when ["/top/b.md Renamed", "/top/new.txt Untracked", "/top/src/a.rs Modified"]
    break renamed(false) when ["/top/b.md Renamed", "/top/new.txt Untracked", "/top/src/a.rs Modified"]
}

seed changed_lines {
    make gone_lines("a\nb\nc\n", "a\nB\nnew\nc\n") when [1]
    make came_lines("a\nb\nc\n", "a\nB\nnew\nc\n") when [1, 2]
    break gone_lines("a\nb\nc\n", "new\na\nb\nc\n") when [1]
}

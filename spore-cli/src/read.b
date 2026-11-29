```rust
fn copied_after(changed: bool) -> Result<String, String> {
    let root = std::env::temp_dir().join(format!("spore-lockfile-{changed}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let target = root.join("target");
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let theirs = root.join("Cargo.lock");
    std::fs::write(&theirs, "one").map_err(|e| e.to_string())?;
    let ours = lockfile(&root, &target)?;
    std::fs::write(&ours, "spore's").map_err(|e| e.to_string())?;
    std::fs::write(&theirs, if changed { "two" } else { "one" }).map_err(|e| e.to_string())?;
    std::fs::File::options().write(true).open(&theirs).and_then(|f| f.set_modified(std::time::UNIX_EPOCH)).map_err(|e| e.to_string())?;
    let held = std::fs::read_to_string(lockfile(&root, &target)?).map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(&root);
    held
}
```

seed lockfile {
    make copied_after(true) when "two"
    break copied_after(false) when "two"
}

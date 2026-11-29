```rust
fn settled_pair(name: &str, fresh_files: &[(&str, &str)], onto_files: &[&str]) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let base = std::env::temp_dir().join(format!("sapling-settled-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let fresh = base.join("fresh");
    let onto = base.join("onto");
    std::fs::create_dir_all(&fresh).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&onto).map_err(|e| e.to_string())?;
    for (file, text) in fresh_files {
        std::fs::write(fresh.join(file), text).map_err(|e| e.to_string())?;
    }
    for file in onto_files {
        std::fs::write(onto.join(file), "a").map_err(|e| e.to_string())?;
    }
    Ok((fresh, onto))
}

fn kept_its_date(staged: &str) -> Result<bool, String> {
    let (fresh, onto) = settled_pair(&format!("date-{}", staged.len()), &[("lib.rs", staged)], &["lib.rs"])?;
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(onto.join("lib.rs")).and_then(|f| f.set_modified(long_ago)).map_err(|e| e.to_string())?;
    settled(&fresh, &onto)?;
    let now = std::fs::metadata(onto.join("lib.rs")).and_then(|m| m.modified()).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(fresh.parent().unwrap_or(&fresh));
    Ok(now == long_ago)
}

fn left_on_stage(fresh_files: &[&str]) -> Result<Vec<String>, String> {
    let written: Vec<(&str, &str)> = fresh_files.iter().map(|file| (*file, "a")).collect();
    let (fresh, onto) = settled_pair(&format!("left-{}", fresh_files.len()), &written, &["kept.rs", "gone.rs"])?;
    settled(&fresh, &onto)?;
    let mut names: Vec<String> = std::fs::read_dir(&onto).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    let _ = std::fs::remove_dir_all(fresh.parent().unwrap_or(&fresh));
    Ok(names)
}
```

seed settled {
    make kept_its_date("a") when true
    break kept_its_date("b") when true
}

seed settled as leaving {
    make left_on_stage(["kept.rs"]) when ["kept.rs"]
    break left_on_stage(["kept.rs", "gone.rs"]) when ["kept.rs"]
}

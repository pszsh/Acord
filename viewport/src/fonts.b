```rust
fn source_of(installed_as: &str) -> Result<String, String> {
    let file = std::env::temp_dir().join("acord-fonts").join(installed_as);
    std::fs::create_dir_all(file.parent().ok_or("a scratch font has a folder")?).map_err(|e| e.to_string())?;
    let index = (0..).map_while(decoded).position(|sfnt| {
        let mut one = fontdb::Database::new();
        one.load_font_data(sfnt);
        one.faces().any(|face| face.families.iter().any(|(name, _)| name == CODE) && face.weight == fontdb::Weight::NORMAL && face.style == fontdb::Style::Normal)
    });
    let sfnt = decoded(index.ok_or("pll has a regular face")?).ok_or("the regular pll decodes")?;
    std::fs::write(&file, sfnt).map_err(|e| e.to_string())?;
    let mut db = fontdb::Database::new();
    db.load_font_file(&file).map_err(|e| e.to_string())?;
    let loaded: Vec<fontdb::FaceInfo> = db.faces().cloned().collect();
    for mut face in loaded {
        db.remove_face(face.id);
        face.families = vec![(installed_as.to_string(), fontdb::Language::English_UnitedStates)];
        db.push_face_info(face);
    }
    let system = with_bundled(String::new(), db);
    let query = fontdb::Query { families: &[fontdb::Family::Name(installed_as)], ..fontdb::Query::default() };
    let id = system.db().query(&query).ok_or_else(|| format!("a {installed_as} face is found"))?;
    Ok(match system.db().face(id).map(|face| &face.source) {
        Some(fontdb::Source::Binary(_)) => "bundled".to_string(),
        _ => "installed".to_string(),
    })
}

fn source_of_the_code_font() -> Result<String, String> {
    source_of(CODE)
}
```

seed with_bundled {
    make source_of_the_code_font() when "bundled"
    break source_of("pll Mono") when "bundled"
}

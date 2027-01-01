seed split as parted {
    make parted(b"# Rent\n\n\x00ACORD-ARCHIVE\x00\nPKzip") when Some((7, b"PKzip".to_vec()))
    break parted(b"# Rent\n\n\x00ACORD-ARCHIVE\x00\nnot a zip") when Some((7, b"PKzip".to_vec()))

    make parted(b"# Rent\n\n<!-- acord-archive\nUEt6aXA=\n-->\n") when Some((7, b"PKzip".to_vec()))
    break parted(b"# Rent\n\n<!-- acord-archive\nUEt6aXA=\n-->\nand a line after it\n") when Some((7, b"PKzip".to_vec()))
}

seed of as companion {
    make companion(Path::new("/nowhere/notes/Bills/Rent.md"), Path::new("/nowhere/notes")).to_string_lossy().into_owned() when "/nowhere/notes/.external/notes/Bills/Rent.md.acord"
    break companion(Path::new("/nowhere/other/Bills/Rent.md"), Path::new("/nowhere/notes")).to_string_lossy().into_owned() when "/nowhere/notes/.external/notes/Bills/Rent.md.acord"

    as on_windows
    make on_windows(Path::new("\\\\?\\C:\\other\\Rent.md"), Path::new("/nowhere/notes")).to_string_lossy().into_owned() when "/nowhere/notes/.external/C..other.Rent.md.acord"
    break on_windows(Path::new("\\\\!\\C:\\other\\Rent.md"), Path::new("/nowhere/notes")).to_string_lossy().into_owned() when "/nowhere/notes/.external/C..other.Rent.md.acord"
}

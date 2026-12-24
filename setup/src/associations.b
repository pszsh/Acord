seed extensions {
    make extensions("# Heading\n\nSome prose.\n- .md\n- txt\n").unwrap_or_default() when ["md", "txt"]
    break extensions("# Heading\n\n- .md\n- plain text\n").unwrap_or_default() when ["md", "txt"]
}

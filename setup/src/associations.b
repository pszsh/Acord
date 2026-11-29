seed extensions {
    make extensions("# Heading\n\nSome prose.\n- .md\n- txt\n") when ["md", "txt"]
    break extensions("# Heading\n\n- .md\n- plain text\n") when ["md", "txt"]
}

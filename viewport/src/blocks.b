seed kinds_split as split {
    make split("# Title\n\nlet a = 1\n---\n", "") when ["heading", "text", "hr", "text"]
    break split("# Title\n\nlet a = 1\n---\n", "a") when ["heading", "text", "hr", "text"]
}

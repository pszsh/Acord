seed replaced {
    make replaced(true).unwrap() when "755 new 1"
    break replaced(false).unwrap() when "755 new 1"
}

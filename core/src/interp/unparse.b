seed stmt {
    make stmt(&crate::interp::parse::parse_program("(a | b) & c").unwrap()[0], 0).unwrap() when "(a | b) & c"
    break stmt(&crate::interp::parse::parse_program("a | b & c").unwrap()[0], 0).unwrap() when "(a | b) & c"
}

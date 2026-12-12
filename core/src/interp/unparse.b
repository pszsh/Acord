seed stmt {
    make stmt(crate::interp::parse::parse_program("(a | b) & c")[0], 0) when "(a | b) & c"
    break stmt(crate::interp::parse::parse_program("a | b & c")[0], 0) when "(a | b) & c"
}

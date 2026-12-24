seed parse {
    make parse("seed half as h {\n    make h(7) when 3\n    break h(8) when 3\n}\n", Path::new("t.b")).map(|file| file.blocks[0].aliases.clone()).unwrap_or_default() when ["h"]
    break parse("seed half as h\n    make h(7) when 3\n    break h(8) when 3\n}\n", Path::new("t.b")).map(|file| file.blocks[0].aliases.clone()).unwrap_or_default() when ["h"]
}


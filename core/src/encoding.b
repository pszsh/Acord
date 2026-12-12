seed open {
    make Layout::name(open([255, 254, 65, 0, 66, 0])[1]) when "UTF-16LE with BOM"
    break Layout::name(open([255, 254, 65, 0, 66])[1]) when "UTF-16LE with BOM"
}

seed open {
    make open([99, 97, 102, 233, 32, 110, 111, 105, 114])[0] when "café noir"
    break open([99, 97, 102, 233, 0, 110, 111, 105, 114])[0] when "café noir"
}

seed open {
    make open([0, 0, 0, 13, 73, 72, 68, 82, 0])[0] when "«00 00 00 0D»IHDR«00»"
    break open([0, 0, 0, 13, 73, 72, 68, 0])[0] when "«00 00 00 0D»IHD«00»"
}

seed open {
    make Layout::name(open([97, 13, 10, 98, 13, 10])[1]) when "UTF-8, CRLF"
    break Layout::name(open([97, 13, 10, 98, 10])[1]) when "UTF-8, CRLF"
}

seed Layout::encode {
    make Layout::encode(open([99, 97, 102, 233])[1], "caf☃") when Err("windows-1252 has no '☃' (line 1).")
    break Layout::encode(open([99, 97, 102, 233])[1], "café") when Err("windows-1252 has no '☃' (line 1).")
}

seed Layout::encode {
    make Layout::encode(open([0, 1, 2, 3])[1], "«00 01 FF»abcd") when [0, 1, 255, 97, 98, 99, 100]
    break Layout::encode(open([0, 1, 2, 3])[1], "«00 01 FG»abcd") when [0, 1, 255, 97, 98, 99, 100]
}

seed spot {
    make spot("ab«01 02 03»", View::default(), 7)[0] when 3
    break spot("ab«01 02 03»", View::default(), 4)[0] when 3
}

seed readings {
    make readings([0, 0, 128, 63], Order::Little)[6][1] when "1"
    break readings([0, 0, 128, 63], Order::Big)[6][1] when "1"
}

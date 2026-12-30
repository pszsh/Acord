let marks = "1\thalf\tpassing\tpassing\t/t/a.b\t7\t10"
let test = "seed half {\n    make half(4) when 2\n    break half(5) when 2\n}"

seed seed_pressed as pressed {
    make pressed(marks, test, None, 0) when (1usize, None)
    break pressed(marks, test, None, 1) when (1usize, None)

    make pressed(marks, test, None, 1) when (5usize, None)
    break pressed(marks, test, None, 2) when (5usize, None)

    make pressed(marks, test, Some("/t/a.b"), 1) when (0usize, Some(7usize))
    break pressed(marks, test, Some("/t/other.b"), 1) when (0usize, Some(7usize))
}

seed line_gone_to as gone {
    make gone("one\ntwo\nthree", 2) when Some(2usize)
    break gone("one\ntwo", 2) when Some(2usize)
}

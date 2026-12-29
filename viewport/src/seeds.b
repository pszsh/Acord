let tests = "seed half as h {\n    make h(4) when 2\n}\n\nseed Coil::rings {\n    make Coil::rings(1) when 2\n}\n"
let wanted = [(2usize, Standing::NotPassing, 1usize, 3usize), (3, Standing::Absent, 9, 9), (5, Standing::NotPassing, 5, 7)]

seed places_unproven as places {
    make places(tests, "# A title\n\nfn half(x) { x / 2 }\nfn other(x) { x }\n\n    pub fn rings(l) { l }") when wanted
    break places(tests, "# A title\n\nfn halves(x) { x / 2 }\nfn other(x) { x }\n\n    pub fn rings(l) { l }") when wanted
}

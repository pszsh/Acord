seed written {
    make written(&[&["4", "/= A1 * 3"]]) when ["let cell_0_0_0: a64 = 4", "let cell_0_1_0 = cell_0_0_0.clone() * 3", "/= cell_0_1_0"]
    break written(&[&["4", "/= A1() * 3"]]) when ["let cell_0_0_0: a64 = 4", "let cell_0_1_0 = cell_0_0_0.clone() * 3", "/= cell_0_1_0"]

    seed written {
        make written(&[&["/= B1 + 1", "/= C1 + 1", "2"]]) when ["let cell_0_2_0: a64 = 2", "let cell_0_1_0 = cell_0_2_0.clone() + 1", "/= cell_0_1_0", "let cell_0_0_0 = cell_0_1_0.clone() + 1", "/= cell_0_0_0"]
        break written(&[&["/= B1 + 1", "/= A1 + 1", "2"]]) when ["let cell_0_2_0: a64 = 2", "let cell_0_1_0 = cell_0_2_0.clone() + 1", "/= cell_0_1_0", "let cell_0_0_0 = cell_0_1_0.clone() + 1", "/= cell_0_0_0"]
    }
}

seed written {
    make written(&[&["/= B1", "/= A1"]]) when ["A1: cycle", "B1: cycle"]
    break written(&[&["/= B1", ""]]) when ["A1: cycle", "B1: cycle"]
}

seed written {
    make written(&[&["/= sum(@budget:B1:B3)", "1"], &["", "rent"], &["", "2.5"]]) when ["let cell_0_1_0: a64 = 1", "let cell_0_1_2: a64 = 2.5", "let cell_0_0_0 = sum(&[a64::from(cell_0_1_0.clone()), a64::from(cell_0_1_2.clone())])", "/= cell_0_0_0"]
    break written(&[&["/= sum(@budgets:B1:B3)", "1"], &["", "rent"], &["", "2.5"]]) when ["let cell_0_1_0: a64 = 1", "let cell_0_1_2: a64 = 2.5", "let cell_0_0_0 = sum(&[a64::from(cell_0_1_0.clone()), a64::from(cell_0_1_2.clone())])", "/= cell_0_0_0"]
}

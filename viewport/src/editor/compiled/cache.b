seed shares_a_folder as again {
    make again("/nowhere/Bills.md", "/nowhere/Bills.md", false) when true
    break again("/nowhere/Bills.md", "/nowhere/Rent.md", false) when true

    seed shares_a_folder as together {
        make together("/nowhere/Bills.md", "/nowhere/Bills.md", true) when false
        break together("/nowhere/Bills.md", "/nowhere/Bills.md", false) when false
    }
}

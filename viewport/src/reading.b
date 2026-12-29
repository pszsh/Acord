seed tasks_after as edited {
    make edited("- [ ] one", "words\n- [ ] one") when [1usize]
    break edited("- [ ] one", "- [ ] one") when [1usize]

    seed reads_again as unchanged {
        make unchanged("- [ ] one", "- [ ] one") when false
        break unchanged("- [ ] one", "- [x] one") when false
    }
}
